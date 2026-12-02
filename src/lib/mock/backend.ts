// Simulated backend for "web preview" mode (`npm run web`): lets you test the whole UI in a normal
// browser, without Rust or Tauri. It mirrors src-tauri: commands (commands/*.rs), event validation
// (core/event.rs, core/text.rs), the engine (dedup, history ring, stats, 100 ms batching: bridge.rs)
// and the connection lifecycle (connector/supervisor.rs, with shortened delays).
//
// What it does NOT do: talk to TikTok, persist to disk, or reproduce queue backpressure.
// Keep in sync with the Rust side when commands or limits change.

import { LIMITS, type AppInfo, type Settings } from "../config";
import type { ConnectionState, ConnectorStats } from "../connection";
import {
  MAX_SIMULATE_REPEAT,
  type EngineStats,
  type EventKind,
  type EventSnapshot,
  type EventSource,
  type EventUser,
  type LiveEvent,
  type SimulateRequest,
  type SimulateResult,
  type StreamPayload,
} from "../events";

// ---------------------------------------------------------------- push events (Tauri `listen` stand-in)

type Handler = (event: { payload: never }) => void;
const listeners = new Map<string, Set<Handler>>();

export function mockListen<T>(event: string, handler: (e: { payload: T }) => void): () => void {
  const set = listeners.get(event) ?? new Set<Handler>();
  const h = handler as unknown as Handler;
  set.add(h);
  listeners.set(event, set);
  return () => {
    set.delete(h);
  };
}

function emit(event: string, payload: unknown): void {
  for (const h of listeners.get(event) ?? []) h({ payload } as { payload: never });
}

// ---------------------------------------------------------------- text hygiene (core/text.rs)

const INVISIBLE = /[\u200B\u200E\u200F\u202A-\u202E\u2060-\u2064\u2066-\u2069\uFEFF]/;
const CONTROL = /\p{Cc}/u;

function cleanText(input: string, maxChars: number): string {
  let out = "";
  let count = 0;
  for (const ch of input) {
    if (count >= maxChars) break;
    let c = ch;
    if (c === "\n" || c === "\r" || c === "\t") c = " ";
    else if (CONTROL.test(c) || INVISIBLE.test(c)) continue;
    out += c;
    count++;
  }
  return out.trim();
}

function normalizeUsername(input: string): string | null {
  const name = input.trim().replace(/^@+/, "");
  return /^[A-Za-z0-9_.]{1,24}$/.test(name) ? name : null;
}

// ---------------------------------------------------------------- event model (core/event.rs)

const MAX_USERNAME_CHARS = 64;
const MAX_GIFT_NAME_CHARS = 64;
const MAX_COUNT = 1_000_000;

let seq = 0;
const nextId = () => `evt-${Date.now().toString(16)}-${(seq++).toString(16)}`;

function buildEvent(
  source: EventSource,
  user: EventUser | undefined,
  kind: EventKind,
  maxMessageChars: number,
  dedupKey?: string,
): LiveEvent {
  let clean: EventKind = kind;
  switch (kind.type) {
    case "chat": {
      const message = cleanText(kind.payload.message, maxMessageChars);
      if (message === "") throw new Error("chat message is empty");
      clean = { type: "chat", payload: { message } };
      break;
    }
    case "gift": {
      const gift_name = cleanText(kind.payload.gift_name, MAX_GIFT_NAME_CHARS);
      if (gift_name === "") throw new Error("gift name is empty");
      if (kind.payload.count < 1) throw new Error("count must be at least 1");
      clean = { type: "gift", payload: { ...kind.payload, gift_name, count: Math.min(kind.payload.count, MAX_COUNT) } };
      break;
    }
    case "like": {
      if (kind.payload.count < 1) throw new Error("count must be at least 1");
      clean = { type: "like", payload: { ...kind.payload, count: Math.min(kind.payload.count, MAX_COUNT) } };
      break;
    }
    default:
      break;
  }

  let cleanUser: EventUser | undefined;
  if (user) {
    const username = cleanText(user.username, MAX_USERNAME_CHARS);
    if (username === "") throw new Error("username is empty");
    cleanUser = { ...user, username };
  } else if (clean.type !== "room_status") {
    throw new Error("event requires a user");
  }

  const event: LiveEvent = { id: nextId(), timestamp_ms: Date.now(), source, kind: clean };
  if (cleanUser) event.user = cleanUser;
  if (dedupKey) event.dedup_key = dedupKey;
  return event;
}

// ---------------------------------------------------------------- settings (storage/files.rs, kept in localStorage)

const SETTINGS_KEY = "rlive-web-preview:settings";

const DEFAULT_SETTINGS: Settings = {
  ui: { sidebar_collapsed: false },
  connection: { username: "" },
  limits: { max_feed_events: 500, max_message_len: 300 },
  audio: { master_volume: 100 },
  tts: {
    enabled: true,
    volume: 100,
    max_chars: 200,
    blacklist: [],
    dedupe_window_secs: 30,
    voice: "",
    rate: 0,
  },
};

const clamp = (v: number, min: number, max: number) => Math.min(max, Math.max(min, Math.round(v)));

function clampSettings(s: Settings): Settings {
  return {
    ui: { sidebar_collapsed: Boolean(s.ui?.sidebar_collapsed) },
    connection: { username: String(s.connection?.username ?? "") },
    limits: {
      max_feed_events: clamp(
        Number(s.limits?.max_feed_events ?? DEFAULT_SETTINGS.limits.max_feed_events),
        LIMITS.maxFeedEvents.min,
        LIMITS.maxFeedEvents.max,
      ),
      max_message_len: clamp(
        Number(s.limits?.max_message_len ?? DEFAULT_SETTINGS.limits.max_message_len),
        LIMITS.maxMessageLen.min,
        LIMITS.maxMessageLen.max,
      ),
    },
    audio: { master_volume: clamp(Number(s.audio?.master_volume ?? DEFAULT_SETTINGS.audio.master_volume), 0, 100) },
    tts: { ...DEFAULT_SETTINGS.tts, ...s.tts },
  };
}

function loadSettings(): Settings {
  try {
    const raw = localStorage.getItem(SETTINGS_KEY);
    if (raw) return clampSettings(JSON.parse(raw) as Settings);
  } catch {
    /* storage unavailable or damaged: start from defaults */
  }
  return clampSettings(DEFAULT_SETTINGS);
}

function persistSettings(s: Settings): void {
  try {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify(s));
  } catch {
    /* private mode / quota: settings just last for this tab */
  }
}

let settings: Settings = loadSettings();

// ---------------------------------------------------------------- engine (core/engine.rs + bridge.rs)

const BATCH_WINDOW_MS = 100;
const MAX_BATCH = 200;
const DEDUP_CAPACITY = 2048;

let history: LiveEvent[] = []; // oldest first
let stats: EngineStats = { received: 0, delivered: 0, duplicates: 0, dropped: 0 };
let connectorStats: ConnectorStats = { emitted: 0, overflow: 0, unmapped: 0, invalid: 0 };
const seenKeys = new Set<string>();
let pending: LiveEvent[] = [];
let flushTimer: ReturnType<typeof setTimeout> | null = null;

function rememberKey(key: string): boolean {
  if (seenKeys.has(key)) return false;
  if (seenKeys.size >= DEDUP_CAPACITY) {
    const oldest = seenKeys.values().next().value;
    if (oldest !== undefined) seenKeys.delete(oldest);
  }
  seenKeys.add(key);
  return true;
}

function flush(): void {
  flushTimer = null;
  while (pending.length > 0) {
    const batch = pending.splice(0, MAX_BATCH);
    const payload: StreamPayload = { events: batch, stats: { ...stats }, connector: { ...connectorStats }, resync: false };
    emit("live-events", payload);
  }
}

function submit(event: LiveEvent): void {
  stats.received++;
  if (event.dedup_key && !rememberKey(event.dedup_key)) {
    stats.duplicates++;
    return;
  }
  history.push(event);
  const limit = settings.limits.max_feed_events;
  if (history.length > limit) history = history.slice(history.length - limit);
  stats.delivered++;
  pending.push(event);
  flushTimer ??= setTimeout(flush, BATCH_WINDOW_MS);
}

// ---------------------------------------------------------------- fake TikTok traffic + connection lifecycle

const DISCONNECTED: ConnectionState = {
  status: "disconnected",
  target: null,
  attempt: 0,
  message: null,
  retry_in_ms: null,
  connected_at_ms: null,
};

let conn: ConnectionState = DISCONNECTED;
let sessionId = 0;

function publish(next: ConnectionState): void {
  conn = next;
  emit("connection-state", conn);
}

const sleep = (ms: number, id: number) =>
  new Promise<boolean>((resolve) => setTimeout(() => resolve(id === sessionId), ms));

const pick = <T>(items: readonly T[]): T => items[Math.floor(Math.random() * items.length)] as T;

const NAMES = ["amy", "budi", "citra", "dewi_88", "eko.p", "fajar", "gita", "hendra", "indah", "joko"];
const MESSAGES = [
  "halo kak! 👋",
  "semangat bang 🔥",
  "first!",
  "lagu apa ini?",
  "Hello from Batam",
  "gg",
  "keren banget",
  "salam dari Jakarta",
  "bisa request lagu?",
  "mantap 👏👏",
];
const GIFTS: { id: number; name: string; diamonds: number }[] = [
  { id: 5655, name: "Rose", diamonds: 1 },
  { id: 5269, name: "TikTok", diamonds: 1 },
  { id: 5487, name: "Finger Heart", diamonds: 5 },
  { id: 5760, name: "Galaxy", diamonds: 1000 },
  { id: 6064, name: "Lion", diamonds: 29999 },
];

let fakeSeq = 0;

function randomTikTokEvent(): LiveEvent {
  const name = pick(NAMES);
  const user: EventUser = { username: name, nickname: name.toUpperCase(), user_id: `uid-${name}` };
  const key = `mock-${Date.now().toString(36)}-${fakeSeq++}`;
  const limit = settings.limits.max_message_len;
  const roll = Math.random() * 100;
  let kind: EventKind;
  if (roll < 40) kind = { type: "chat", payload: { message: pick(MESSAGES) } };
  else if (roll < 65) kind = { type: "like", payload: { count: 1 + Math.floor(Math.random() * 15) } };
  else if (roll < 80) kind = { type: "join" };
  else if (roll < 90) {
    const g = pick(GIFTS);
    kind = {
      type: "gift",
      payload: { gift_id: g.id, gift_name: g.name, count: 1 + Math.floor(Math.random() * 5), diamond_value: g.diamonds },
    };
  } else if (roll < 95) kind = { type: "follow" };
  else kind = { type: "share" };
  return buildEvent("tiktok", user, kind, limit, key);
}

type Scenario = "ok" | "flaky" | "offline" | "fail" | "notfound";

/** The username picks the behaviour, so every state of the connection panel can be tested. */
function scenarioOf(target: string): Scenario {
  const t = target.toLowerCase();
  if (t.startsWith("notfound")) return "notfound";
  if (t.startsWith("offline")) return "offline";
  if (t.startsWith("fail")) return "fail";
  if (t.startsWith("flaky")) return "flaky";
  return "ok";
}

const MAX_FAILURES = 5;
const FLAKY_DROP_AFTER_MS = 8000;

/** Emits fake events until the session ends. Resolves true if the connection dropped by itself. */
async function traffic(id: number, dropAfterMs: number): Promise<boolean> {
  const until = Date.now() + dropAfterMs;
  let n = 0;
  let last: LiveEvent | null = null;
  while (id === sessionId) {
    if (Date.now() >= until) return true;
    if (!(await sleep(300 + Math.random() * 900, id))) return false;
    n++;
    if (n % 10 === 0) {
      connectorStats = { ...connectorStats, unmapped: connectorStats.unmapped + 1 }; // a message type we can't map
      continue;
    }
    connectorStats = { ...connectorStats, emitted: connectorStats.emitted + 1 };
    if (last && n % 6 === 0) {
      submit({ ...last, id: nextId() }); // TikTok resending a message: dropped by the dedup key
    } else {
      last = randomTikTokEvent();
      submit(last);
    }
  }
  return false;
}

async function runSession(id: number, target: string): Promise<void> {
  const scenario = scenarioOf(target);
  let failures = 0;
  let lastError = "";

  while (id === sessionId) {
    publish({
      status: "connecting",
      target,
      attempt: failures,
      message: failures > 0 ? lastError : null,
      retry_in_ms: null,
      connected_at_ms: null,
    });
    if (!(await sleep(900, id))) return;

    if (scenario === "notfound") {
      publish({ ...DISCONNECTED, status: "failed", target, message: "User not found. Check the username." });
      return;
    }

    if (scenario === "offline" || scenario === "fail") {
      failures++;
      lastError = scenario === "offline" ? "This user is not live right now." : "Could not get a signature from the signing service (simulated).";
    } else {
      publish({
        status: "connected",
        target,
        attempt: failures,
        message: null,
        retry_in_ms: null,
        connected_at_ms: Date.now(),
      });
      submit(buildEvent("tiktok", undefined, { type: "room_status", payload: { state: "live" } }, 300, `mock-room-${id}-${failures}`));
      const dropped = await traffic(id, scenario === "flaky" ? FLAKY_DROP_AFTER_MS : Number.POSITIVE_INFINITY);
      if (!dropped || id !== sessionId) return;
      failures = 1;
      lastError = "Connection lost (simulated).";
    }

    if (failures >= MAX_FAILURES) {
      publish({
        ...DISCONNECTED,
        status: "failed",
        target,
        attempt: failures,
        message: `Gave up after ${failures} attempts. ${lastError}`,
      });
      return;
    }

    // Shortened versions of the real backoff (2, 4, 8, 16, 32, 60 s; 30 s minimum when not live).
    const base = scenario === "offline" ? 6000 : Math.min(2000 * 2 ** (failures - 1), 8000);
    const delay = Math.round(base * (0.8 + Math.random() * 0.4));
    publish({ status: "reconnecting", target, attempt: failures, message: lastError, retry_in_ms: delay, connected_at_ms: null });
    if (!(await sleep(delay, id))) return;
  }
}

// ---------------------------------------------------------------- commands (commands/*.rs)

function simulateOnce(req: SimulateRequest): LiveEvent {
  const user: EventUser = { username: req.username };
  const limit = settings.limits.max_message_len;
  switch (req.type) {
    case "chat":
      return buildEvent("simulator", user, { type: "chat", payload: { message: req.message } }, limit);
    case "gift":
      return buildEvent("simulator", user, { type: "gift", payload: { gift_name: req.gift_name, count: req.count } }, limit);
    case "like":
      return buildEvent("simulator", user, { type: "like", payload: { count: req.count } }, limit);
    case "follow":
      return buildEvent("simulator", user, { type: "follow" }, limit);
    case "share":
      return buildEvent("simulator", user, { type: "share" }, limit);
    case "join":
      return buildEvent("simulator", user, { type: "join" }, limit);
  }
}

const COMMANDS: Record<string, (args: Record<string, unknown>) => unknown> = {
  get_app_info: (): AppInfo => ({
    name: "RLive",
    version: "0.1.0",
    platform: "browser",
    debug_build: true,
    data_dir: "Web preview: stored in this browser (localStorage)",
    config_dir: "Web preview: stored in this browser (localStorage)",
    log_file: "Web preview: no log file (browser console only)",
    notes: [
      {
        file: "settings.json",
        kind: "created",
        message: "Web preview mode: events are simulated and settings stay in this browser, not on disk.",
      },
    ],
  }),

  get_settings: (): Settings => structuredClone(settings),

  update_settings: (args): Settings => {
    const next = clampSettings(args.settings as Settings);
    const name = next.connection.username.trim().replace(/^@+/, "");
    if (name !== "" && normalizeUsername(name) === null) {
      throw new Error("Use a TikTok username: letters, numbers, underscores or dots.");
    }
    settings = { ...next, connection: { username: name } };
    persistSettings(settings);
    if (history.length > settings.limits.max_feed_events) {
      history = history.slice(history.length - settings.limits.max_feed_events);
    }
    return structuredClone(settings);
  },

  get_event_snapshot: (): EventSnapshot => ({
    events: history.slice(),
    stats: { ...stats },
    connector: { ...connectorStats },
  }),

  clear_events: (): void => {
    history = [];
  },

  simulate_event: (args): SimulateResult => {
    const repeat = clamp(Number(args.repeat ?? 1), 1, MAX_SIMULATE_REPEAT);
    const request = args.request as SimulateRequest;
    let accepted = 0;
    for (let i = 0; i < repeat; i++) {
      submit(simulateOnce(request));
      accepted++;
    }
    return { accepted, dropped: 0 };
  },

  get_connection_state: (): ConnectionState => ({ ...conn }),

  connect_live: (args): void => {
    const target = normalizeUsername(String(args.username ?? ""));
    if (target === null) throw new Error("Use a TikTok username: letters, numbers, underscores or dots.");
    if (settings.connection.username !== target) {
      settings = { ...settings, connection: { username: target } };
      persistSettings(settings);
    }
    const id = ++sessionId;
    void runSession(id, target);
  },

  disconnect_live: (): void => {
    sessionId++;
    publish(DISCONNECTED);
  },
};

export async function mockInvoke<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  const handler = COMMANDS[command];
  if (!handler) throw new Error(`Web preview: command "${command}" is not simulated.`);
  return handler(args ?? {}) as T;
}
