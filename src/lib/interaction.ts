// Mirrors src-tauri/src/interaction/{rule,executor}.rs and tts/mod.rs. Keep in sync.

export type Activity =
  | "chat_received"
  | "gift_received"
  | "follow_received"
  | "like_received"
  | "share_received"
  | "user_joined"
  | "manual_trigger";

export const ACTIVITIES: { id: Activity; label: string }[] = [
  { id: "chat_received", label: "Chat received" },
  { id: "gift_received", label: "Gift received" },
  { id: "follow_received", label: "Follow received" },
  { id: "like_received", label: "Like received" },
  { id: "share_received", label: "Share received" },
  { id: "user_joined", label: "User joined" },
  { id: "manual_trigger", label: "Manual trigger (run on demand)" },
];

export type NumberMode = "at_least" | "exactly";
export type KeywordMode = "any" | "all";

export type Condition =
  | { type: "username"; value: string }
  | { type: "gift_id"; value: number }
  | { type: "gift_name"; value: string }
  | { type: "gift_count"; mode: NumberMode; value: number }
  | { type: "like_count"; mode: NumberMode; value: number }
  | { type: "diamond_value"; min: number }
  | { type: "message_contains"; value: string }
  | { type: "keywords"; values: string[]; mode: KeywordMode }
  | { type: "message_exact"; value: string; case_sensitive: boolean };

export type ConditionType = Condition["type"];

export type CounterUnit = "gift_count" | "like_count" | "diamond_value";

export type CounterAction =
  | { op: "add"; amount: number; per: CounterUnit | null }
  | { op: "set"; value: number }
  | { op: "reset" };

export type Interaction =
  | { type: "play_sound"; sound_id: string }
  | { type: "speak"; text: string }
  | { type: "show_alert"; title: string; text: string }
  | { type: "send_websocket"; text: string }
  | { type: "update_counter"; counter: string; action: CounterAction }
  | { type: "delay"; ms: number };

export type InteractionType = Interaction["type"];

export interface Rule {
  /** Empty for a new rule; the backend assigns one. */
  id: string;
  name: string;
  enabled: boolean;
  activity: Activity;
  conditions: Condition[];
  interactions: Interaction[];
  cooldown_ms: number;
}

export type ExecStatus = "running" | "succeeded" | "failed" | "skipped";

export interface ExecutionRecord {
  id: number;
  rule_id: string;
  rule_name: string;
  trigger: string;
  started_ms: number;
  finished_ms: number | null;
  status: ExecStatus;
  message: string | null;
}

export interface InteractionSnapshot {
  executions: ExecutionRecord[];
  counters: Record<string, number>;
}

export interface TtsStatus {
  provider: string;
  available: boolean;
  enabled: boolean;
  queued: number;
  capabilities: { volume: boolean; voices: boolean };
  last_error: string | null;
  note: string | null;
}

export interface VoiceInfo {
  name: string;
  /** Language tag such as id-ID or en-US; empty if unknown. */
  language: string;
}

export interface SoundEntry {
  id: string;
  name: string;
  file: string;
  volume: number;
  duration_ms?: number;
}

export const CONDITION_LABEL: Record<ConditionType, string> = {
  username: "Username is",
  gift_id: "Gift ID is",
  gift_name: "Gift name is",
  gift_count: "Gift count",
  like_count: "Like count",
  diamond_value: "Diamond value at least",
  message_contains: "Message contains",
  keywords: "Message has keywords",
  message_exact: "Message is exactly",
};

/** Which conditions make sense for an activity (mirrors Condition::requires in Rust). */
export function conditionTypesFor(activity: Activity): ConditionType[] {
  switch (activity) {
    case "gift_received":
      return ["username", "gift_name", "gift_id", "gift_count", "diamond_value"];
    case "like_received":
      return ["username", "like_count"];
    case "chat_received":
      return ["username", "message_contains", "keywords", "message_exact"];
    case "manual_trigger":
      return [];
    default:
      return ["username"];
  }
}

export function newCondition(type: ConditionType): Condition {
  switch (type) {
    case "username":
    case "gift_name":
    case "message_contains":
      return { type, value: "" };
    case "message_exact":
      return { type, value: "", case_sensitive: false };
    case "gift_id":
      return { type, value: 0 };
    case "gift_count":
    case "like_count":
      return { type, mode: "at_least", value: 1 };
    case "diamond_value":
      return { type, min: 1 };
    case "keywords":
      return { type, values: [], mode: "any" };
  }
}

export const INTERACTION_LABEL: Record<InteractionType, string> = {
  play_sound: "Play sound",
  speak: "Speak text",
  show_alert: "Show alert",
  send_websocket: "Send WebSocket message",
  update_counter: "Update counter",
  delay: "Wait",
};

export function newInteraction(type: InteractionType, firstSoundId = ""): Interaction {
  switch (type) {
    case "play_sound":
      return { type, sound_id: firstSoundId };
    case "speak":
      return { type, text: "Thanks {username}!" };
    case "show_alert":
      return { type, title: "{nickname}", text: "just did something!" };
    case "send_websocket":
      return { type, text: "{username}" };
    case "update_counter":
      return { type, counter: "", action: { op: "add", amount: 1, per: null } };
    case "delay":
      return { type, ms: 1000 };
  }
}

export function newRule(): Rule {
  return {
    id: "",
    name: "",
    enabled: true,
    activity: "gift_received",
    conditions: [],
    interactions: [],
    cooldown_ms: 0,
  };
}

export function summarizeRule(rule: Rule): string {
  const activity = ACTIVITIES.find((a) => a.id === rule.activity)?.label ?? rule.activity;
  const c = rule.conditions.length;
  const i = rule.interactions.length;
  return `${activity} · ${c} ${c === 1 ? "condition" : "conditions"} · ${i} ${i === 1 ? "action" : "actions"}`;
}

export const STATUS_TEXT: Record<ExecStatus, string> = {
  running: "Running",
  succeeded: "Done",
  failed: "Failed",
  skipped: "Skipped",
};

export const PLACEHOLDER_HELP = "{username} {nickname} {message} {gift} {count}";
