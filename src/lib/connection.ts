// Mirrors src-tauri/src/connector/mod.rs. Keep in sync.

export type ConnectionStatus = "disconnected" | "connecting" | "connected" | "reconnecting" | "failed";

export interface ConnectionState {
  status: ConnectionStatus;
  target: string | null;
  attempt: number;
  message: string | null;
  retry_in_ms: number | null;
  connected_at_ms: number | null;
}

/** What the connector could not turn into events. Explains "connected but nothing shows up". */
export interface ConnectorStats {
  emitted: number;
  overflow: number;
  unmapped: number;
  invalid: number;
}

export const STATUS_LABEL: Record<ConnectionStatus, string> = {
  disconnected: "Not connected",
  connecting: "Connecting…",
  connected: "Connected",
  reconnecting: "Reconnecting…",
  failed: "Connection failed",
};

export function formatDuration(totalSeconds: number): string {
  const s = Math.max(0, Math.floor(totalSeconds));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${pad(h)}:${pad(m)}:${pad(s % 60)}`;
}

export interface LogLine {
  at_ms: number;
  level: "info" | "warn" | "error";
  text: string;
}
