import { create } from "zustand";
import { api } from "../lib/api";
import type { ExecutionRecord, InteractionSnapshot, Rule, SoundEntry, TtsStatus } from "../lib/interaction";

interface InteractionStore {
  rules: Rule[];
  sounds: SoundEntry[];
  executions: ExecutionRecord[];
  counters: Record<string, number>;
  tts: TtsStatus | null;
  applySnapshot: (snapshot: InteractionSnapshot) => void;
  /** Reloads rules, sounds, execution log and speech status from the backend. */
  load: () => Promise<void>;
  reloadRules: () => Promise<void>;
  reloadSounds: () => Promise<void>;
}

export const useInteraction = create<InteractionStore>((set) => ({
  rules: [],
  sounds: [],
  executions: [],
  counters: {},
  tts: null,

  applySnapshot: (snapshot) => set({ executions: snapshot.executions, counters: snapshot.counters }),

  load: async () => {
    const [rules, sounds, snapshot, tts] = await Promise.all([
      api.rules(),
      api.sounds(),
      api.interactionState(),
      api.ttsStatus(),
    ]);
    set({ rules, sounds, executions: snapshot.executions, counters: snapshot.counters, tts });
  },
  reloadRules: async () => set({ rules: await api.rules() }),
  reloadSounds: async () => set({ sounds: await api.sounds() }),
}));
