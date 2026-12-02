import { invoke } from "@tauri-apps/api/core";
import type { AppInfo, Settings } from "./config";
import type { ConnectionState, LogLine } from "./connection";
import type { OverlayConfig, OverlayStatus, TestKind } from "./overlay";
import type { InteractionSnapshot, Rule, SoundEntry, TtsStatus, VoiceInfo } from "./interaction";
import type { EventSnapshot, SimulateRequest, SimulateResult } from "./events";

function call<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  if (!("__TAURI_INTERNALS__" in window)) {
    return Promise.reject(
      new Error("The RLive backend is not available. Start the app with `npm run tauri dev`."),
    );
  }
  return invoke<T>(command, args).catch((e: unknown) => {
    throw new Error(typeof e === "string" ? e : e instanceof Error ? e.message : "Unknown backend error");
  });
}

export const api = {
  appInfo: () => call<AppInfo>("get_app_info"),
  getSettings: () => call<Settings>("get_settings"),
  eventSnapshot: () => call<EventSnapshot>("get_event_snapshot"),
  clearEvents: () => call<void>("clear_events"),
  simulate: (request: SimulateRequest, repeat: number) =>
    call<SimulateResult>("simulate_event", { request, repeat }),
  connectionState: () => call<ConnectionState>("get_connection_state"),
  connectionLog: () => call<LogLine[]>("get_connection_log"),
  connect: (username: string) => call<void>("connect_live", { username }),
  disconnect: () => call<void>("disconnect_live"),
  rules: () => call<Rule[]>("get_rules"),
  saveRule: (rule: Rule) => call<Rule>("save_rule", { rule }),
  deleteRule: (id: string) => call<void>("delete_rule", { id }),
  duplicateRule: (id: string) => call<Rule>("duplicate_rule", { id }),
  setRuleEnabled: (id: string, enabled: boolean) => call<void>("set_rule_enabled", { id, enabled }),
  runRule: (id: string) => call<void>("run_rule", { id }),
  interactionState: () => call<InteractionSnapshot>("get_interaction_state"),
  resetCounters: () => call<void>("reset_counters"),
  ttsStatus: () => call<TtsStatus>("get_tts_status"),
  ttsVoices: () => call<VoiceInfo[]>("get_tts_voices"),
  ttsTest: (text?: string) => call<void>("tts_test", { text: text ?? null }),
  sounds: () => call<SoundEntry[]>("get_sounds"),
  importSound: (path: string) => call<SoundEntry>("import_sound", { path }),
  deleteSound: (id: string) => call<void>("delete_sound", { id }),
  setSoundVolume: (id: string, volume: number) => call<void>("set_sound_volume", { id, volume }),
  playSound: (id: string) => call<void>("play_sound", { id }),
  stopSounds: () => call<void>("stop_sounds"),
  overlayConfig: () => call<OverlayConfig>("get_overlay_config"),
  overlayDefaults: () => call<OverlayConfig>("get_overlay_defaults"),
  overlayStatus: () => call<OverlayStatus>("get_overlay_status"),
  saveOverlayConfig: (config: OverlayConfig) => call<OverlayConfig>("save_overlay_config", { config }),
  regenerateOverlayToken: () => call<OverlayConfig>("regenerate_overlay_token"),
  overlayTest: (kind: TestKind) => call<number>("overlay_send_test", { kind }),
  updateSettings: (settings: Settings) => call<Settings>("update_settings", { settings }),
};
