import { create } from "zustand";
import { api } from "../lib/api";
import type { OverlayConfig, OverlayStatus } from "../lib/overlay";

interface OverlayStore {
  config: OverlayConfig | null;
  status: OverlayStatus | null;
  setStatus: (status: OverlayStatus) => void;
  setConfig: (config: OverlayConfig) => void;
  load: () => Promise<void>;
}

export const useOverlay = create<OverlayStore>((set) => ({
  config: null,
  status: null,
  setStatus: (status) => set({ status }),
  setConfig: (config) => set({ config }),
  load: async () => {
    const [config, status] = await Promise.all([api.overlayConfig(), api.overlayStatus()]);
    set({ config, status });
  },
}));
