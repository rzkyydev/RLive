import { useEffect, useState } from "react";
import { PageHeader } from "../components/PageHeader";
import { Panel, Row } from "../components/Panel";
import { api } from "../lib/api";
import type { VoiceInfo } from "../lib/interaction";
import { LIMITS, type LoadNote, type Settings as SettingsData } from "../lib/config";
import { Icon } from "../lib/icons";
import { useApp } from "../stores/appStore";
import { useInteraction } from "../stores/interactionStore";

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
  ttsVoice: string;
  ttsRate: string;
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
    ttsVoice: s.tts.voice,
    ttsRate: String(s.tts.rate),
  };
}

function parseWhole(value: string): number | null {
  return /^\d{1,6}$/.test(value.trim()) ? Number(value) : null;
}

function parseRate(value: string): number | null {
  return /^-?\d{1,2}$/.test(value.trim()) && Math.abs(Number(value)) <= 10 ? Number(value) : null;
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
  const tts = useInteraction((st) => st.tts);
  const [voices, setVoices] = useState<VoiceInfo[]>([]);
  const [voiceNote, setVoiceNote] = useState<string | null>(null);
  const [speaking, setSpeaking] = useState(false);
  const [speech, setSpeech] = useState<{ tone: "ok" | "error"; text: string } | null>(null);

  const canSpeak = tts?.available ?? false;
  useEffect(() => {
    if (!canSpeak) return;
    let cancelled = false;
    api
      .ttsVoices()
      .then((list) => !cancelled && setVoices(list))
      .catch((e) => !cancelled && setVoiceNote(e instanceof Error ? e.message : String(e)));
    return () => {
      cancelled = true;
    };
  }, [canSpeak]);

  if (!saved || !draft || !info) return null;

  const usernameOk = draft.username.trim() === "" || USERNAME_RE.test(draft.username.trim());
  const feed = parseWhole(draft.maxFeed);
  const msgLen = parseWhole(draft.maxMessage);
  const ttsVolume = parseWhole(draft.ttsVolume);
  const ttsMax = parseWhole(draft.ttsMaxChars);
  const ttsDedupe = parseWhole(draft.ttsDedupe);
  const ttsRate = parseRate(draft.ttsRate);
  const valid =
    usernameOk && feed !== null && msgLen !== null && ttsVolume !== null && ttsMax !== null && ttsDedupe !== null && ttsRate !== null;
  const dirty = JSON.stringify(draft) !== JSON.stringify(toDraft(saved));

  const update = (patch: Partial<Draft>) => {
    setDraft({ ...draft, ...patch });
    setMessage(null);
  };

  const save = async () => {
    if (!valid || feed === null || msgLen === null || ttsVolume === null || ttsMax === null || ttsDedupe === null || ttsRate === null) return;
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
          voice: draft.ttsVoice,
          rate: ttsRate,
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

  const testVoice = async () => {
    setSpeaking(true);
    setSpeech(null);
    try {
      await api.ttsTest();
      setSpeech({ tone: "ok", text: "Spoken." });
    } catch (e) {
      setSpeech({ tone: "error", text: e instanceof Error ? e.message : String(e) });
    } finally {
      setSpeaking(false);
      // Refresh the engine status so a problem it reported is shown above.
      void api.ttsStatus().then((status) => useInteraction.setState({ tts: status })).catch(() => undefined);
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
          <p className={`mb-3 ${canSpeak ? "text-mute" : "text-warn"}`}>
            {canSpeak
              ? "Speech uses the voices built into Windows. It works offline and needs no account."
              : "No speech engine is available on this system (the built-in engine is Windows only), so nothing is spoken. Rules with a “Speak text” action report a failure."}
          </p>
          {tts?.note && <p className="mb-3 text-warn">{tts.note}</p>}
          {tts?.last_error && (
            <p role="alert" className="mb-3 text-live">
              {tts.last_error}
            </p>
          )}
          <label className="mb-3 flex items-center gap-2">
            <input type="checkbox" checked={draft.ttsEnabled} onChange={(e) => update({ ttsEnabled: e.target.checked })} />
            <span>Speech enabled</span>
          </label>
          {canSpeak && (
            <div className="mb-4 grid grid-cols-[1fr_140px_auto] items-end gap-4">
              <label className="block">
                <span className="mb-1 block text-mute">Voice</span>
                <select className="input" value={draft.ttsVoice} onChange={(e) => update({ ttsVoice: e.target.value })}>
                  <option value="">System default</option>
                  {draft.ttsVoice && !voices.some((v) => v.name === draft.ttsVoice) && <option value={draft.ttsVoice}>{draft.ttsVoice}</option>}
                  {voices.map((v) => (
                    <option key={v.name} value={v.name}>
                      {v.language ? `${v.name} (${v.language})` : v.name}
                    </option>
                  ))}
                </select>
                {voiceNote && <span className="mt-1 block text-faint">{voiceNote}</span>}
                {voices.length > 0 && !voices.some((v) => v.language.toLowerCase().startsWith("id")) && (
                  <span className="mt-1 block text-warn">
                    No Indonesian voice is installed, so Indonesian chat is read with another language&apos;s pronunciation and sounds unclear. Add one in
                    Windows Settings → Time &amp; language → Speech → Add voices, then reopen RLive.
                  </span>
                )}
              </label>
              <label className="block">
                <span className="mb-1 block text-mute">Speed (−10 to 10)</span>
                <input className="input" inputMode="numeric" value={draft.ttsRate} onChange={(e) => update({ ttsRate: e.target.value })} aria-invalid={ttsRate === null} />
              </label>
              <button type="button" className="btn" disabled={speaking || dirty} onClick={() => void testVoice()} title={dirty ? "Save first: the test uses the saved settings" : undefined}>
                {speaking ? "Speaking…" : "Test voice"}
              </button>
            </div>
          )}
          {speech && (
            <p role="status" className={`mb-3 ${speech.tone === "ok" ? "text-ok" : "text-live"}`}>
              {speech.text}
            </p>
          )}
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
          <Row label="Log file">
            <code className="font-mono text-[12px]">{info.log_file}</code>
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
