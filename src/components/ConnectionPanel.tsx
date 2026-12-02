import { useEffect, useState } from "react";
import { api } from "../lib/api";
import { formatDuration, STATUS_LABEL, type ConnectionStatus, type LogLine } from "../lib/connection";
import { useNow } from "../hooks/useNow";
import { useApp } from "../stores/appStore";
import { useConnection } from "../stores/connectionStore";
import { useEvents } from "../stores/eventStore";
import { Panel, Row } from "./Panel";
import { StatusDot } from "./StatusDot";

export const TONE: Record<ConnectionStatus, "idle" | "ok" | "warn" | "live"> = {
  disconnected: "idle",
  connecting: "warn",
  connected: "ok",
  reconnecting: "warn",
  failed: "live",
};

const USERNAME_RE = /^@?[A-Za-z0-9_.]{1,24}$/;

export function ConnectionPanel() {
  const saved = useApp((s) => s.settings?.connection.username ?? "");
  const state = useConnection((s) => s.state);
  const commandError = useConnection((s) => s.commandError);
  const connect = useConnection((s) => s.connect);
  const disconnect = useConnection((s) => s.disconnect);
  const connector = useEvents((s) => s.connector);

  const [log, setLog] = useState<LogLine[]>([]);
  const [logOpen, setLogOpen] = useState(false);
  const [copied, setCopied] = useState(false);
  const [username, setUsername] = useState(saved);
  const [touched, setTouched] = useState(false);
  useEffect(() => {
    if (!touched) setUsername(saved);
  }, [saved, touched]);

  // The log changes whenever the connection state does, so it is re-read then (no polling).
  useEffect(() => {
    if (!logOpen) return;
    let cancelled = false;
    api.connectionLog().then((lines) => !cancelled && setLog(lines)).catch(() => undefined);
    return () => {
      cancelled = true;
    };
  }, [logOpen, state.status, state.attempt, state.message]);

  const copyLog = async () => {
    const text = [...log].reverse().map((l) => `${new Date(l.at_ms).toISOString()} ${l.level.toUpperCase()} ${l.text}`).join("\n");
    try {
      await navigator.clipboard.writeText(text);
      setCopied(true);
      setTimeout(() => setCopied(false), 1500);
    } catch {
      /* nothing to do: the lines are selectable */
    }
  };

  const active = state.status !== "disconnected" && state.status !== "failed";
  const now = useNow(state.status === "connected");
  const trimmed = username.trim();
  const valid = USERNAME_RE.test(trimmed);
  const duration =
    state.status === "connected" && state.connected_at_ms !== null
      ? formatDuration((now - state.connected_at_ms) / 1000)
      : null;

  return (
    <Panel title="Connection">
      <div className="mb-3 flex items-center gap-2">
        <StatusDot tone={TONE[state.status]} />
        <span className="font-semibold">{STATUS_LABEL[state.status]}</span>
        {state.status === "reconnecting" && state.retry_in_ms !== null && (
          <span className="text-mute">
            · retrying in {Math.max(1, Math.round(state.retry_in_ms / 1000))} s (attempt {state.attempt + 1})
          </span>
        )}
      </div>

      {state.message && (
        <p role="status" className={`mb-3 ${state.status === "failed" ? "text-live" : "text-mute"}`}>
          {state.message}
        </p>
      )}

      <div className="flex items-end gap-2">
        <label className="min-w-0 flex-1">
          <span className="mb-1 block text-mute">TikTok username</span>
          <input
            id="connection-username"
            className="input"
            value={active ? (state.target ?? username) : username}
            onChange={(e) => {
              setTouched(true);
              setUsername(e.target.value);
            }}
            onKeyDown={(e) => {
              if (e.key === "Enter" && !active && valid) void connect(trimmed);
            }}
            placeholder="username"
            spellCheck={false}
            autoComplete="off"
            disabled={active}
            aria-invalid={trimmed !== "" && !valid}
          />
        </label>
        {active ? (
          <button type="button" className="btn" onClick={() => void disconnect()}>
            Disconnect
          </button>
        ) : (
          <button type="button" className="btn btn-primary" disabled={!valid} onClick={() => void connect(trimmed)}>
            {state.status === "failed" ? "Try again" : "Connect"}
          </button>
        )}
      </div>
      {commandError && (
        <p role="alert" className="mt-2 text-live">
          {commandError}
        </p>
      )}

      <div className="mt-4">
        <Row label="Live duration">
          {duration ?? <span className="text-faint">—</span>}
        </Row>
        <Row label="Events delivered by the connector">{connector.emitted}</Row>
        {(connector.unmapped > 0 || connector.invalid > 0 || connector.overflow > 0) && (
          <Row label="Skipped (unrecognised / invalid / dropped)">
            {connector.unmapped} / {connector.invalid} / {connector.overflow}
          </Row>
        )}
      </div>

      <div className="mt-3">
        <button type="button" className="text-mute underline-offset-2 hover:text-ink hover:underline" aria-expanded={logOpen} onClick={() => setLogOpen(!logOpen)}>
          {logOpen ? "Hide connection log" : "Show connection log"}
        </button>
        {logOpen && (
          <div className="mt-2 rounded-md border border-line bg-bg/60">
            <div className="flex items-center justify-between border-b border-line px-3 py-1.5 text-[12px] text-faint">
              <span>Newest first. Shows why a connection ended.</span>
              <button type="button" className="btn h-6 px-2 text-[12px]" onClick={() => void copyLog()}>
                {copied ? "Copied" : "Copy"}
              </button>
            </div>
            <ul className="selectable max-h-56 overflow-y-auto px-3 py-1 font-mono text-[12px]">
              {log.length === 0 && <li className="py-1 text-faint">Nothing yet.</li>}
              {log.map((l, i) => (
                <li key={`${l.at_ms}-${i}`} className={`py-0.5 ${l.level === "error" ? "text-live" : l.level === "warn" ? "text-warn" : "text-mute"}`}>
                  <span className="text-faint">{new Date(l.at_ms).toLocaleTimeString([], { hour12: false })}</span> {l.text}
                </li>
              ))}
            </ul>
          </div>
        )}
      </div>

      <p className="mt-3 text-faint">
        TikTok has no official API for LIVE events. RLive uses an unofficial connector that talks only to TikTok. It
        needs no account, password or API key, but it can stop working when TikTok changes or if TikTok blocks your
        network.
      </p>
    </Panel>
  );
}
