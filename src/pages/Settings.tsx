import { useState } from "react";
import { PageHeader } from "../components/PageHeader";
import { Panel, Row } from "../components/Panel";
import { LIMITS, type LoadNote, type Settings as SettingsData } from "../lib/config";
import { Icon } from "../lib/icons";
import { useApp } from "../stores/appStore";

const USERNAME_RE = /^@?[A-Za-z0-9_.]{1,24}$/;

interface Draft {
  username: string;
  maxFeed: string;
  maxMessage: string;
  ttsEnabled: boolean;
  ttsVolume: string;
  ttsMaxChars: string;
  ttsDedupe: string;
  ttsBlacklist: string;
}

function toDraft(s: SettingsData): Draft {
  return {
    username: s.connection.username,
    maxFeed: String(s.limits.max_feed_events),
    maxMessage: String(s.limits.max_message_len),
    ttsEnabled: s.tts.enabled,
    ttsVolume: String(s.tts.volume),
    ttsMaxChars: String(s.tts.max_chars),
    ttsDedupe: String(s.tts.dedupe_window_secs),
    ttsBlacklist: s.tts.blacklist.join("\n"),
  };
}

function parseWhole(value: string): number | null {
  return /^\d{1,6}$/.test(value.trim()) ? Number(value) : null;
}

const NOTE_LABEL: Record<LoadNote["kind"], string> = {
  created: "Created",
  migrated: "Upgraded",
  recovered: "Recovered",
  repaired: "Repaired",
};

export default function Settings() {
  const saved = useApp((s) => s.settings);
  const info = useApp((s) => s.info);
  const saveSettings = useApp((s) => s.saveSettings);

  const [draft, setDraft] = useState<Draft | null>(saved ? toDraft(saved) : null);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState<{ tone: "ok" | "error"; text: string } | null>(null);
  const [copied, setCopied] = useState(false);

  if (!saved || !draft || !info) return null;

  const usernameOk = draft.username.trim() === "" || USERNAME_RE.test(draft.username.trim());
  const feed = parseWhole(draft.maxFeed);
  const msgLen = parseWhole(draft.maxMessage);
  const ttsVolume = parseWhole(draft.ttsVolume);
  const ttsMax = parseWhole(draft.ttsMaxChars);
  const ttsDedupe = parseWhole(draft.ttsDedupe);
  const valid =
    usernameOk && feed !== null && msgLen !== null && ttsVolume !== null && ttsMax !== null && ttsDedupe !== null;
  const dirty = JSON.stringify(draft) !== JSON.stringify(toDraft(saved));

  const update = (patch: Partial<Draft>) => {
    setDraft({ ...draft, ...patch });
    setMessage(null);
  };

  const save = async () => {
    if (!valid || feed === null || msgLen === null || ttsVolume === null || ttsMax === null || ttsDedupe === null) return;
    setBusy(true);
    setMessage(null);
    try {
      const stored = await saveSettings({
        ...saved,
        connection: { username: draft.username.trim().replace(/^@/, "") },
        limits: { max_feed_events: feed, max_message_len: msgLen },
        tts: {
          enabled: draft.ttsEnabled,
          volume: ttsVolume,
          max_chars: ttsMax,
          dedupe_window_secs: ttsDedupe,
          blacklist: draft.ttsBlacklist.split("\n"),
        },
      });
      const next = toDraft(stored);
      const adjusted =
        next.maxFeed !== String(feed) ||
        next.maxMessage !== String(msgLen) ||
        next.ttsVolume !== String(ttsVolume) ||
        next.ttsMaxChars !== String(ttsMax) ||
        next.ttsDedupe !== String(ttsDedupe);
      setDraft(next);
      setMessage({
        tone: "ok",
        text: adjusted ? "Saved. Some values were outside the allowed range and were adjusted." : "Settings saved.",
      });
    } catch (e) {
      setMessage({ tone: "error", text: e instanceof Error ? e.message : String(e) });
    } finally {
      setBusy(false);
    }
  };

  const copyPath = async () => {
    try {
      await navigator.clipboard.writeText(info.config_dir);
      setCopied(true);
      setTimeout(() => setCopied(false), 1500);
    } catch {
      setMessage({ tone: "error", text: "Could not copy to the clipboard." });
    }
  };

  return (
    <>
      <PageHeader title="Settings" description="Stored locally. Nothing leaves this computer." />

      <div className="flex max-w-2xl flex-col gap-4">
        <Panel title="TikTok">
          <label className="block">
            <span className="mb-1 block text-mute">Default username</span>
            <input
              className="input"
              value={draft.username}
              onChange={(e) => update({ username: e.target.value })}
              placeholder="username"
              spellCheck={false}
              autoComplete="off"
              aria-invalid={!usernameOk}
              aria-describedby="username-help"
            />
            <span id="username-help" className={`mt-1 block ${usernameOk ? "text-faint" : "text-live"}`}>
              {usernameOk
                ? "Letters, numbers, underscores and dots. Used when connecting (Phase 3). No password is ever needed."
                : `Use up to ${LIMITS.usernameMax} letters, numbers, underscores or dots.`}
            </span>
          </label>
        </Panel>

        <Panel title="Limits">
          <div className="grid grid-cols-2 gap-4">
            <label className="block">
              <span className="mb-1 block text-mute">Events kept in the feed</span>
              <input
                className="input"
                inputMode="numeric"
                value={draft.maxFeed}
                onChange={(e) => update({ maxFeed: e.target.value })}
                aria-invalid={feed === null}
              />
              <span className="mt-1 block text-faint">
                {LIMITS.maxFeedEvents.min}–{LIMITS.maxFeedEvents.max}. Bounds memory use.
              </span>
            </label>
            <label className="block">
              <span className="mb-1 block text-mute">Longest chat message</span>
              <input
                className="input"
                inputMode="numeric"
                value={draft.maxMessage}
                onChange={(e) => update({ maxMessage: e.target.value })}
                aria-invalid={msgLen === null}
              />
              <span className="mt-1 block text-faint">
                {LIMITS.maxMessageLen.min}–{LIMITS.maxMessageLen.max} characters. Longer text is cut.
              </span>
            </label>
          </div>
        </Panel>

        <Panel title="Text-to-speech">
          <p className="mb-3 text-warn">
            No speech engine is installed in this build, so nothing is spoken yet. These rules are applied as soon as an
            engine is added; rules with a “Speak text” action report a failure until then.
          </p>
          <label className="mb-3 flex items-center gap-2">
            <input type="checkbox" checked={draft.ttsEnabled} onChange={(e) => update({ ttsEnabled: e.target.checked })} />
            <span>Speech enabled</span>
          </label>
          <div className="grid grid-cols-3 gap-4">
            <label className="block">
              <span className="mb-1 block text-mute">Volume (0–100)</span>
              <input className="input" inputMode="numeric" value={draft.ttsVolume} onChange={(e) => update({ ttsVolume: e.target.value })} aria-invalid={ttsVolume === null} />
            </label>
            <label className="block">
              <span className="mb-1 block text-mute">Longest text (20–500)</span>
              <input className="input" inputMode="numeric" value={draft.ttsMaxChars} onChange={(e) => update({ ttsMaxChars: e.target.value })} aria-invalid={ttsMax === null} />
            </label>
            <label className="block">
              <span className="mb-1 block text-mute">Skip repeats for (seconds)</span>
              <input className="input" inputMode="numeric" value={draft.ttsDedupe} onChange={(e) => update({ ttsDedupe: e.target.value })} aria-invalid={ttsDedupe === null} />
            </label>
          </div>
          <label className="mt-3 block">
            <span className="mb-1 block text-mute">Never speak text containing (one per line)</span>
            <textarea
              className="input h-24 resize-y py-2"
              value={draft.ttsBlacklist}
              onChange={(e) => update({ ttsBlacklist: e.target.value })}
              spellCheck={false}
            />
          </label>
        </Panel>

        <div className="flex items-center gap-3">
          <button type="button" className="btn btn-primary" disabled={!dirty || !valid || busy} onClick={() => void save()}>
            {busy ? "Saving…" : "Save changes"}
          </button>
          <button type="button" className="btn" disabled={!dirty || busy} onClick={() => update(toDraft(saved))}>
            Discard
          </button>
          {message && (
            <span role="status" className={message.tone === "ok" ? "text-ok" : "text-live"}>
              {message.text}
            </span>
          )}
        </div>

        <Panel
          title="Local data"
          aside={
            <button type="button" className="btn" onClick={() => void copyPath()}>
              <Icon name="copy" size={14} />
              {copied ? "Copied" : "Copy path"}
            </button>
          }
        >
          <Row label="Config folder">
            <code className="font-mono text-[12px]">{info.config_dir}</code>
          </Row>
          <Row label="Version">
            {info.version} {info.debug_build ? "(debug build)" : ""}
          </Row>
          <p className="mt-3 text-faint">
            Changes are written safely and the previous file is backed up. A damaged file is kept in a corrupt folder
            and never deleted silently.
          </p>
        </Panel>

        {info.notes.length > 0 && (
          <Panel title="Startup log">
            <ul className="flex flex-col gap-2">
              {info.notes.map((n) => (
                <li key={`${n.file}-${n.kind}`} className="flex gap-3">
                  <span
                    className={`mt-px h-fit shrink-0 rounded border px-1.5 text-[11px] ${
                      n.kind === "recovered" || n.kind === "repaired"
                        ? "border-warn/50 text-warn"
                        : "border-line-strong text-mute"
                    }`}
                  >
                    {NOTE_LABEL[n.kind]}
                  </span>
                  <span className="selectable min-w-0">
                    <code className="font-mono text-[12px]">{n.file}</code>
                    <span className="text-mute"> — {n.message}</span>
                  </span>
                </li>
              ))}
            </ul>
          </Panel>
        )}
      </div>
    </>
  );
}
