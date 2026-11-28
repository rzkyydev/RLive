import { listen } from "@tauri-apps/api/event";
import { useEffect } from "react";
import { api } from "../lib/api";
import type { ConnectionState } from "../lib/connection";
import { useConnection } from "../stores/connectionStore";

/** Keeps the connection store in sync with the backend (push events, no polling). */
export function useConnectionStream(enabled: boolean) {
  useEffect(() => {
    if (!enabled) return;
    let disposed = false;
    let unlisten: (() => void) | undefined;

    void (async () => {
      const un = await listen<ConnectionState>("connection-state", ({ payload }) => {
        useConnection.getState().set(payload);
      });
      if (disposed) {
        un();
        return;
      }
      unlisten = un;
      const current = await api.connectionState();
      if (!disposed) useConnection.getState().set(current);
    })().catch((e) => console.error("Connection state unavailable", e));

    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [enabled]);
}
