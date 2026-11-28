import { useState } from "react";
import { api } from "../lib/api";
import { MAX_SIMULATE_REPEAT, type SimulateRequest } from "../lib/events";
import { Panel } from "./Panel";

type Kind = SimulateRequest["type"];
const KINDS: { id: Kind; label: string }[] = [
  { id: "chat", label: "Chat" },
  { id: "gift", label: "Gift" },
  { id: "follow", label: "Follow" },
  { id: "like", label: "Like" },
  { id: "share", label: "Share" },
  { id: "join", label: "Join" },
];

const whole = (v: string, min: number, max: number) =>
  /^\d{1,7}$/.test(v.trim()) && Number(v) >= min && Number(v) <= max ? Number(v) : null;

export function Simulator() {
  const [kind, setKind] = useState<Kind>("chat");
  const [username, setUsername] = useState("viewer1");
  const [message, setMessage] = useState("Hello from the simulator");
  const [giftName, setGiftName] = useState("Rose");
  const [count, setCount] = useState("1");
  const [repeat, setRepeat] = useState("1");
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<{ tone: "ok" | "error"; text: string } | null>(null);

  const countN = whole(count, 1, 1_000_000);
  const repeatN = whole(repeat, 1, MAX_SIMULATE_REPEAT);
  const needsCount = kind === "gift" || kind === "like";
  const valid =
    username.trim() !== "" &&
    repeatN !== null &&
    (!needsCount || countN !== null) &&
    (kind !== "chat" || message.trim() !== "") &&
    (kind !== "gift" || giftName.trim() !== "");

  const build = (): SimulateRequest | null => {
    const name = username.trim();
    switch (kind) {
      case "chat":
        return { type: "chat", username: name, message };
      case "gift":
        return countN === null ? null : { type: "gift", username: name, gift_name: giftName, count: countN };
      case "like":
        return countN === null ? null : { type: "like", username: name, count: countN };
      default:
        return { type: kind, username: name };
    }
  };

  const send = async () => {
    const request = build();
    if (!request || repeatN === null) return;
    setBusy(true);
    setResult(null);
    try {
      const r = await api.simulate(request, repeatN);
      setResult({
        tone: r.dropped > 0 ? "error" : "ok",
        text: r.dropped > 0 ? `Sent ${r.accepted}, ${r.dropped} dropped (queue full).` : `Sent ${r.accepted}.`,
      });
    } catch (e) {
      setResult({ tone: "error", text: e instanceof Error ? e.message : String(e) });
    } finally {
      setBusy(false);
    }
  };

  return (
    <Panel title="Event simulator" aside={<span className="text-faint">Uses the same pipeline as real events</span>}>
      <div className="mb-3 flex flex-wrap gap-1.5" role="group" aria-label="Event type">
        {KINDS.map((k) => (
          <button
            key={k.id}
            type="button"
            aria-pressed={kind === k.id}
            onClick={() => setKind(k.id)}
            className={`h-7 rounded-md border px-3 transition-colors ${
              kind === k.id ? "border-accent/60 bg-accent/10 text-ink" : "border-line-strong text-mute hover:text-ink"
            }`}
          >
            {k.label}
          </button>
        ))}
      </div>

      <div className="grid grid-cols-6 gap-3">
        <label className="col-span-2">
          <span className="mb-1 block text-mute">Username</span>
          <input className="input" value={username} onChange={(e) => setUsername(e.target.value)} spellCheck={false} />
        </label>
        {kind === "chat" && (
          <label className="col-span-3">
            <span className="mb-1 block text-mute">Message</span>
            <input className="input" value={message} onChange={(e) => setMessage(e.target.value)} />
          </label>
        )}
        {kind === "gift" && (
          <label className="col-span-2">
            <span className="mb-1 block text-mute">Gift name</span>
            <input className="input" value={giftName} onChange={(e) => setGiftName(e.target.value)} />
          </label>
        )}
        {needsCount && (
          <label>
            <span className="mb-1 block text-mute">Count</span>
            <input
              className="input"
              inputMode="numeric"
              value={count}
              onChange={(e) => setCount(e.target.value)}
              aria-invalid={countN === null}
            />
          </label>
        )}
        <label>
          <span className="mb-1 block text-mute">Repeat</span>
          <input
            className="input"
            inputMode="numeric"
            value={repeat}
            onChange={(e) => setRepeat(e.target.value)}
            aria-invalid={repeatN === null}
            title={`1–${MAX_SIMULATE_REPEAT}. Sends the event several times to test bursts.`}
          />
        </label>
      </div>

      <div className="mt-3 flex items-center gap-3">
        <button type="button" className="btn btn-primary" disabled={!valid || busy} onClick={() => void send()}>
          {busy ? "Sending…" : "Send event"}
        </button>
        {result && (
          <span role="status" className={result.tone === "ok" ? "text-ok" : "text-live"}>
            {result.text}
          </span>
        )}
      </div>
    </Panel>
  );
}
