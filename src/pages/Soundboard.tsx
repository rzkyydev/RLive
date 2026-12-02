import { open } from "@tauri-apps/plugin-dialog";
import { useState } from "react";
import { PageHeader } from "../components/PageHeader";
import { Panel } from "../components/Panel";
import { Slider } from "../components/Slider";
import { api } from "../lib/api";
import { useApp } from "../stores/appStore";
import { useInteraction } from "../stores/interactionStore";

function formatDuration(ms?: number): string {
  if (ms === undefined) return "—";
  const total = Math.round(ms / 1000);
  return `${Math.floor(total / 60)}:${String(total % 60).padStart(2, "0")}`;
}

const message = (e: unknown) => (e instanceof Error ? e.message : String(e));

export default function Soundboard() {
  const sounds = useInteraction((s) => s.sounds);
  const reload = useInteraction((s) => s.reloadSounds);
  const settings = useApp((s) => s.settings);
  const saveSettings = useApp((s) => s.saveSettings);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [confirmId, setConfirmId] = useState<string | null>(null);

  const run = async (action: () => Promise<unknown>) => {
    setError(null);
    try {
      await action();
    } catch (e) {
      setError(message(e));
    }
  };

  const importSound = () =>
    run(async () => {
      const picked = await open({
        multiple: false,
        directory: false,
        filters: [{ name: "Audio", extensions: ["wav", "mp3", "ogg", "flac"] }],
      });
      if (typeof picked !== "string") return; // dialog cancelled
      setBusy(true);
      try {
        await api.importSound(picked);
        await reload();
      } finally {
        setBusy(false);
      }
    });

  const setMaster = (volume: number) =>
    run(async () => {
      if (!settings) return;
      await saveSettings({ ...settings, audio: { master_volume: volume } });
    });

  return (
    <>
      <PageHeader
        title="Soundboard"
        description="Local sounds for alerts and manual play. Files are copied into RLive's folder and streamed from disk when played."
        actions={
          <div className="flex gap-2">
            <button type="button" className="btn" onClick={() => void run(() => api.stopSounds())}>
              Stop all
            </button>
            <button type="button" className="btn btn-primary" disabled={busy} onClick={() => void importSound()}>
              {busy ? "Importing…" : "Import sound"}
            </button>
          </div>
        }
      />

      {error && (
        <div role="alert" className="mb-4 rounded-lg border border-live/40 bg-live/10 px-4 py-2.5">
          {error}
        </div>
      )}

      <div className="flex max-w-3xl flex-col gap-4">
        <Panel title="Master volume">
          <Slider value={settings?.audio.master_volume ?? 100} onCommit={(v) => void setMaster(v)} label="Master volume" />
          <p className="mt-2 text-faint">Applies to every sound, on top of each sound's own volume.</p>
        </Panel>

        <Panel title={`Sounds (${sounds.length})`}>
          {sounds.length === 0 ? (
            <div>
              <p className="text-mute">No sounds yet.</p>
              <p className="mt-1 text-faint">
                Import a WAV, MP3, OGG or FLAC file (up to 25 MB). Then choose it in an Interaction Center rule to play it
                on gifts, follows and more.
              </p>
            </div>
          ) : (
            <ul className="-my-1">
              {sounds.map((sound) => (
                <li key={sound.id} className="flex items-center gap-3 border-b border-line py-2.5 last:border-b-0">
                  <button
                    type="button"
                    className="btn shrink-0"
                    onClick={() => void run(() => api.playSound(sound.id))}
                    aria-label={`Play ${sound.name}`}
                  >
                    Play
                  </button>
                  <div className="min-w-0 flex-1">
                    <div className="truncate font-medium">{sound.name}</div>
                    <div className="text-[12px] text-faint">{formatDuration(sound.duration_ms)}</div>
                  </div>
                  <Slider
                    className="w-44 shrink-0"
                    value={sound.volume}
                    label={`Volume of ${sound.name}`}
                    onCommit={(v) => void run(async () => { await api.setSoundVolume(sound.id, v); await reload(); })}
                  />
                  {confirmId === sound.id ? (
                    <div className="flex shrink-0 gap-1.5">
                      <button
                        type="button"
                        className="btn border-live/50 text-live"
                        onClick={() =>
                          void run(async () => {
                            setConfirmId(null);
                            await api.deleteSound(sound.id);
                            await reload();
                          })
                        }
                      >
                        Delete
                      </button>
                      <button type="button" className="btn" onClick={() => setConfirmId(null)}>
                        Keep
                      </button>
                    </div>
                  ) : (
                    <button type="button" className="btn shrink-0" onClick={() => setConfirmId(sound.id)}>
                      Remove
                    </button>
                  )}
                </li>
              ))}
            </ul>
          )}
        </Panel>
      </div>
    </>
  );
}
