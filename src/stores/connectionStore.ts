import { create } from "zustand";
import { api } from "../lib/api";
import type { ConnectionState } from "../lib/connection";

const DISCONNECTED: ConnectionState = {
  status: "disconnected",
  target: null,
  attempt: 0,
  message: null,
  retry_in_ms: null,
  connected_at_ms: null,
};

interface ConnectionStore {
  state: ConnectionState;
  /** Error from the last connect/disconnect command (e.g. an invalid username). */
  commandError: string | null;
  set: (state: ConnectionState) => void;
  connect: (username: string) => Promise<void>;
  disconnect: () => Promise<void>;
}

export const useConnection = create<ConnectionStore>((set) => ({
  state: DISCONNECTED,
  commandError: null,
  set: (state) => set({ state }),
  connect: async (username) => {
    set({ commandError: null });
    try {
      await api.connect(username);
    } catch (e) {
      set({ commandError: e instanceof Error ? e.message : String(e) });
    }
  },
  disconnect: async () => {
    set({ commandError: null });
    try {
      await api.disconnect();
    } catch (e) {
      set({ commandError: e instanceof Error ? e.message : String(e) });
    }
  },
}));
