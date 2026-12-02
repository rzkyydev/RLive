import { useState } from "react";
import { OverlayStyleFields } from "../components/OverlayStyleFields";
import { PageHeader } from "../components/PageHeader";
import { Panel } from "../components/Panel";
import { StatusDot } from "../components/StatusDot";
import { api } from "../lib/api";
import {
  customSocketUrl,
  overlayUrl,
  type AlertTemplate,
  type OverlayConfig,
  type OverlayKind,
  type TestKind,
} from "../lib/overlay";
import { useOverlay } from "../stores/overlayStore";

const message = (e: unknown) => (e instanceof Error ? e.message : String(e));

function UrlRow({ label, url, hint }: { label: string; url: string; hint?: string }) {
  const [copied, setCopied] = useState(false);
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(url);
      setCopied(true);
      setTimeout(() => setCopied(false), 1500);
    } catch {
      /* the field is selectable, so the user can still copy it by hand */
    }
  };
  return (
    <div className="py-2">
      <div className="mb-1 flex items-baseline justify-between">
        <span className="font-medium">{label}</span>
        {hint && <span className="text-[12px] text-faint">{hint}</span>}
      </div>
      <div className="flex gap-2">
        <input className="input font-mono text-[12px]" readOnly value={url} onFocus={(e) => e.currentTarget.select()} aria-label={`${label} URL`} />
        <button type="button" className="btn shrink-0" onClick={() => void copy()}>
          {copied ? "Copied" : "Copy"}
        </button>
      </div>
    </div>
  );
}

function Preview({ kind, src }: { kind: OverlayKind; src: string | null }) {
  return (
    <div
      className="relative h-60 overflow-hidden rounded-md border border-line"
      style={{
        backgroundColor: "#1c1f2a",
        backgroundImage:
          "linear-gradient(45deg,#22263380 25%,transparent 25%,transparent 75%,#22263380 75%),linear-gradient(45deg,#22263380 25%,transparent 25%,transparent 75%,#22263380 75%)",
        backgroundSize: "20px 20px",
        backgroundPosition: "0 0,10px 10px",
      }}
    >
      {src ? (
        <iframe key={src} title={`${kind} overlay preview`} src={src} className="h-full w-full border-0" sandbox="allow-scripts allow-same-origin" />
      ) : (
        <div className="flex h-full items-center justify-center text-mute">Start the overlay server to see a preview.</div>
      )}
    </div>
  );
}

function AlertRow({ label, template, onChange, likes = false }: { label: string; template: AlertTemplate; onChange: (t: AlertTemplate) => void; likes?: boolean }) {
  return (
    <div className="grid grid-cols-[110px_190px_1fr_auto] items-center gap-3 py-2">
      <label className="flex items-center gap-2">
        <input type="checkbox" checked={template.enabled} onChange={(e) => onChange({ ...template, enabled: e.target.checked })} />
        <span className="font-medium">{label}</span>
      </label>
      <input className="input" value={template.title} maxLength={80} aria-label={`${label} alert title`} onChange={(e) => onChange({ ...template, title: e.target.value })} />
      <input className="input" value={template.text} maxLength={160} aria-label={`${label} alert text`} onChange={(e) => onChange({ ...template, text: e.target.value })} />
      {likes ? (
        <label className="flex items-center gap-1.5 text-mute">
          from
          <input
            className="input w-20"
            inputMode="numeric"
            value={template.min_count}
            onChange={(e) => onChange({ ...template, min_count: Math.max(1, Math.trunc(Number(e.target.value) || 1)) })}
          />
          likes
        </label>
      ) : (
        <span />
      )}
    </div>
  );
}

function Editor({ initial }: { initial: OverlayConfig }) {
  const status = useOverlay((s) => s.status);
  const setConfig = useOverlay((s) => s.setConfig);
  const saved = useOverlay((s) => s.config) ?? initial;
  const [draft, setDraft] = useState<OverlayConfig>(initial);
  const [tab, setTab] = useState<OverlayKind>("chat");
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<{ tone: "ok" | "error"; text: string } | null>(null);
  const [confirmToken, setConfirmToken] = useState(false);

  const port = status?.port ?? saved.port;
  const running = status?.running ?? false;
  const dirty = JSON.stringify({ ...draft, token: "" }) !== JSON.stringify({ ...saved, token: "" });
  const previewSrc = running ? overlayUrl(tab, saved, port) : null;

  const report = (tone: "ok" | "error", text: string) => setResult({ tone, text });

  const save = async () => {
    setBusy(true);
    setResult(null);
    try {
      const stored = await api.saveOverlayConfig(draft);
      setConfig(stored);
      setDraft(stored);
      report("ok", "Saved. Open overlays update right away.");
    } catch (e) {
      report("error", message(e));
    } finally {
      setBusy(false);
    }
  };

  const test = async (kind: TestKind) => {
    setResult(null);
    try {
      const n = await api.overlayTest(kind);
      report("ok", n === 0 ? "Nothing is connected yet." : `Sent to ${n} overlay${n === 1 ? "" : "s"}.`);
    } catch (e) {
      report("error", message(e));
    }
  };

  const regenerate = async () => {
    setConfirmToken(false);
    try {
      const stored = await api.regenerateOverlayToken();
      setConfig(stored);
      setDraft((d) => ({ ...d, token: stored.token }));
      report("ok", "New URLs created. Paste them into OBS again; the old ones no longer work.");
    } catch (e) {
      report("error", message(e));
    }
  };

  const resetLook = async () => {
    try {
      const defaults = await api.overlayDefaults();
      setDraft((d) =>
        tab === "chat"
          ? { ...d, chat: { ...d.chat, style: defaults.chat.style } }
          : { ...d, alerts: { ...d.alerts, style: defaults.alerts.style } },
      );
      report("ok", "The standard look is loaded. Save to apply it.");
    } catch (e) {
      report("error", message(e));
    }
  };

  const setAlert = (key: "gift" | "follow" | "share" | "like", t: AlertTemplate) =>
    setDraft({ ...draft, alerts: { ...draft.alerts, [key]: t } });

  return (
    <div className="flex max-w-4xl flex-col gap-4">
      <Panel title="Overlay server">
        <div className="mb-3 flex items-center gap-2">
          <StatusDot tone={running ? "ok" : "live"} />
          <span className="font-semibold">{running ? `Running on 127.0.0.1:${port}` : "Not running"}</span>
          {running && status && (
            <span className="text-mute">
              · {status.chat_clients} chat, {status.alerts_clients} alerts, {status.custom_clients} custom connected
            </span>
          )}
        </div>
        {status?.error && (
          <p role="alert" className="mb-3 text-live">
            {status.error}
          </p>
        )}
        <label className="block max-w-xs">
          <span className="mb-1 block text-mute">Port (1024–65535)</span>
          <input
            className="input"
            inputMode="numeric"
            value={draft.port}
            onChange={(e) => setDraft({ ...draft, port: Math.trunc(Number(e.target.value) || 0) })}
          />
          <span className="mt-1 block text-faint">The server only listens on this computer (127.0.0.1). The port changes when you save.</span>
        </label>
      </Panel>

      <Panel
        title="URLs for OBS"
        aside={
          confirmToken ? (
            <div className="flex gap-1.5">
              <button type="button" className="btn border-live/50 text-live" onClick={() => void regenerate()}>
                Replace URLs
              </button>
              <button type="button" className="btn" onClick={() => setConfirmToken(false)}>
                Keep
              </button>
            </div>
          ) : (
            <button type="button" className="btn" onClick={() => setConfirmToken(true)}>
              New secret
            </button>
          )
        }
      >
        <UrlRow label="Chat overlay" url={overlayUrl("chat", saved, port)} />
        <UrlRow label="Alerts overlay" url={overlayUrl("alerts", saved, port)} hint="gifts, follows, likes, shares and rule alerts" />
        <UrlRow label="Custom WebSocket" url={customSocketUrl(saved, port)} hint="for your own overlay; receives “Send WebSocket message” actions" />
        <ol className="mt-3 list-decimal space-y-1 pl-5 text-mute marker:text-faint">
          <li>In OBS add a Browser source and paste a URL above (alerts and chat are separate sources).</li>
          <li>Set its width and height to your canvas, for example 1920 × 1080. The background is transparent.</li>
          <li>These URLs contain a secret and only work on this computer. Treat them like a password; use “New secret” if one leaks.</li>
        </ol>
      </Panel>

      <div className="flex gap-1.5" role="tablist" aria-label="Overlay">
        {(["chat", "alerts"] as const).map((k) => (
          <button
            key={k}
            type="button"
            role="tab"
            aria-selected={tab === k}
            onClick={() => setTab(k)}
            className={`h-8 rounded-md border px-4 transition-colors ${tab === k ? "border-accent/60 bg-accent/10 text-ink" : "border-line-strong text-mute hover:text-ink"}`}
          >
            {k === "chat" ? "Chat overlay" : "Alerts overlay"}
          </button>
        ))}
      </div>

      {tab === "chat" ? (
        <Panel title="Chat overlay">
          <div className="mb-4 flex gap-6">
            <label className="flex items-center gap-2">
              <input type="checkbox" checked={draft.chat.enabled} onChange={(e) => setDraft({ ...draft, chat: { ...draft.chat, enabled: e.target.checked } })} />
              Show chat messages
            </label>
            <label className="flex items-center gap-2">
              <input type="checkbox" checked={draft.chat.show_avatars} onChange={(e) => setDraft({ ...draft, chat: { ...draft.chat, show_avatars: e.target.checked } })} />
              Show profile pictures (when TikTok provides them)
            </label>
          </div>
          <OverlayStyleFields style={draft.chat.style} onChange={(style) => setDraft({ ...draft, chat: { ...draft.chat, style } })} />
        </Panel>
      ) : (
        <Panel title="Alerts overlay">
          <OverlayStyleFields style={draft.alerts.style} onChange={(style) => setDraft({ ...draft, alerts: { ...draft.alerts, style } })} />
          <h3 className="mb-1 mt-5 font-semibold">Built-in alerts</h3>
          <p className="mb-1 text-faint">Texts can use {"{username} {nickname} {gift} {count}"}. “Show alert” actions in the Interaction Center appear here too.</p>
          <AlertRow label="Gift" template={draft.alerts.gift} onChange={(t) => setAlert("gift", t)} />
          <AlertRow label="Follow" template={draft.alerts.follow} onChange={(t) => setAlert("follow", t)} />
          <AlertRow label="Share" template={draft.alerts.share} onChange={(t) => setAlert("share", t)} />
          <AlertRow label="Like" template={draft.alerts.like} onChange={(t) => setAlert("like", t)} likes />
        </Panel>
      )}

      <div className="flex items-center gap-3">
        <button type="button" className="btn btn-primary" disabled={!dirty || busy} onClick={() => void save()}>
          {busy ? "Saving…" : "Save changes"}
        </button>
        <button type="button" className="btn" disabled={!dirty || busy} onClick={() => setDraft(saved)}>
          Discard
        </button>
        <button type="button" className="btn" disabled={busy} onClick={() => void resetLook()} title="Loads the standard look for this overlay (font, colours, position...). Nothing changes until you save.">
          Reset look
        </button>
        {result && (
          <span role="status" className={result.tone === "ok" ? "text-ok" : "text-live"}>
            {result.text}
          </span>
        )}
      </div>

      <Panel
        title="Preview"
        aside={
          <div className="flex gap-1.5">
            {(tab === "chat" ? (["chat"] as const) : (["gift", "follow", "like", "share"] as const)).map((k) => (
              <button key={k} type="button" className="btn" disabled={!running} onClick={() => void test(k)}>
                Test {k}
              </button>
            ))}
          </div>
        }
      >
        <Preview kind={tab} src={previewSrc} />
        <p className="mt-2 text-faint">Shows the saved look. Test buttons work even when that alert type is switched off.</p>
      </Panel>
    </div>
  );
}

export default function OverlayStudio() {
  const config = useOverlay((s) => s.config);
  return (
    <>
      <PageHeader title="Overlay Studio" description="Chat and alert overlays for OBS browser sources, served only on this computer." />
      {config ? <Editor initial={config} /> : <p className="text-mute">Loading…</p>}
    </>
  );
}
