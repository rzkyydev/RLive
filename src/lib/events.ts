import type { ConnectorStats } from "./connection";

// Mirrors src-tauri/src/core/event.rs (JSON shape is asserted by a Rust unit test). Keep in sync.

export type EventSource = "tiktok" | "simulator" | "manual";

export interface EventUser {
  username: string;
  nickname?: string;
  user_id?: string;
  avatar_url?: string;
}

export type EventKind =
  | { type: "chat"; payload: { message: string } }
  | {
      type: "gift";
      payload: { gift_id?: number; gift_name: string; count: number; diamond_value?: number };
    }
  | { type: "follow" }
  | { type: "like"; payload: { count: number; total_likes?: number } }
  | { type: "share" }
  | { type: "join" }
  | { type: "room_status"; payload: { state: "live" | "ended"; viewer_count?: number } };

export interface LiveEvent {
  id: string;
  timestamp_ms: number;
  source: EventSource;
  /** Present for every kind except room_status. */
  user?: EventUser;
  kind: EventKind;
  dedup_key?: string;
}

export interface EngineStats {
  received: number;
  delivered: number;
  duplicates: number;
  dropped: number;
}

/** Oldest event first. */
export interface EventSnapshot {
  events: LiveEvent[];
  stats: EngineStats;
  connector: ConnectorStats;
}

/** Payload of the `live-events` Tauri event (oldest first within the batch). */
export interface StreamPayload {
  events: LiveEvent[];
  stats: EngineStats;
  connector: ConnectorStats;
  /** The UI missed events and must reload the snapshot. */
  resync: boolean;
}

export type SimulateRequest =
  | { type: "chat"; username: string; message: string }
  | { type: "gift"; username: string; gift_name: string; count: number }
  | { type: "like"; username: string; count: number }
  | { type: "follow" | "share" | "join"; username: string };

export interface SimulateResult {
  accepted: number;
  dropped: number;
}

export const MAX_SIMULATE_REPEAT = 500;

export type EventType = EventKind["type"];

export const EVENT_TYPES: EventType[] = ["chat", "gift", "follow", "like", "share", "join", "room_status"];

export const EVENT_LABEL: Record<EventType, string> = {
  chat: "Chat",
  gift: "Gift",
  follow: "Follow",
  like: "Like",
  share: "Share",
  join: "Join",
  room_status: "Room",
};

/** One-line, plain-text summary (rendered as text, never as HTML). */
export function describeEvent(event: LiveEvent): string {
  const k = event.kind;
  switch (k.type) {
    case "chat":
      return k.payload.message;
    case "gift":
      return `${k.payload.count}× ${k.payload.gift_name}`;
    case "like":
      return `${k.payload.count} ${k.payload.count === 1 ? "like" : "likes"}`;
    case "follow":
      return "followed";
    case "share":
      return "shared the stream";
    case "join":
      return "joined";
    case "room_status":
      return k.payload.state === "live" ? "LIVE started" : "LIVE ended";
  }
}
