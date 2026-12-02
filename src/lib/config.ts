// Mirrors src-tauri/src/storage/files.rs and commands/app.rs. Keep in sync.

export interface Settings {
  ui: { sidebar_collapsed: boolean };
  connection: { username: string };
  limits: { max_feed_events: number; max_message_len: number };
  audio: { master_volume: number };
  tts: TtsSettings;
}

export interface TtsSettings {
  enabled: boolean;
  volume: number;
  max_chars: number;
  blacklist: string[];
  dedupe_window_secs: number;
  /** Installed voice name; empty = system default. */
  voice: string;
  /** -10 (slowest) to 10 (fastest). */
  rate: number;
}

export type NoteKind = "created" | "migrated" | "recovered" | "repaired";

export interface LoadNote {
  file: string;
  kind: NoteKind;
  message: string;
}

export interface AppInfo {
  name: string;
  version: string;
  platform: string;
  debug_build: boolean;
  data_dir: string;
  config_dir: string;
  log_file: string;
  notes: LoadNote[];
}

export const LIMITS = {
  maxFeedEvents: { min: 50, max: 5000 },
  maxMessageLen: { min: 20, max: 1000 },
  usernameMax: 24,
} as const;
