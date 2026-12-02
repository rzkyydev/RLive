import { create } from "zustand";
import type { PageId } from "../app/nav";
import { api } from "../lib/api";
import type { AppInfo, Settings } from "../lib/config";

type Status = "loading" | "ready" | "error";

interface AppStore {
  page: PageId;
  status: Status;
  error: string | null;
  notice: string | null;
  info: AppInfo | null;
  settings: Settings | null;
  setPage: (page: PageId) => void;
  dismissNotice: () => void;
  init: () => Promise<void>;
  /** Persists settings; resolves with the values the backend actually stored. */
  saveSettings: (settings: Settings) => Promise<Settings>;
  toggleSidebar: () => Promise<void>;
}

export const useApp = create<AppStore>((set, get) => ({
  page: "overview",
  status: "loading",
  error: null,
  notice: null,
  info: null,
  settings: null,

  setPage: (page) => set({ page }),
  dismissNotice: () => set({ notice: null }),

  init: async () => {
    set({ status: "loading", error: null });
    try {
      const [info, settings] = await Promise.all([api.appInfo(), api.getSettings()]);
      set({ info, settings, status: "ready" });
    } catch (e) {
      set({ status: "error", error: e instanceof Error ? e.message : String(e) });
    }
  },

  saveSettings: async (next) => {
    const stored = await api.updateSettings(next);
    set({ settings: stored });
    return stored;
  },

  toggleSidebar: async () => {
    const current = get().settings;
    if (!current) return;
    const next: Settings = {
      ...current,
      ui: { ...current.ui, sidebar_collapsed: !current.ui.sidebar_collapsed },
    };
    set({ settings: next }); // optimistic
    try {
      await api.updateSettings(next);
    } catch (e) {
      set({
        settings: current,
        notice: `Could not save the sidebar preference: ${e instanceof Error ? e.message : String(e)}`,
      });
    }
  },
}));
