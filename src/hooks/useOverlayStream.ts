import { listen } from "@tauri-apps/api/event";
import { useEffect } from "react";
import type { OverlayStatus } from "../lib/overlay";
import { useOverlay } from "../stores/overlayStore";

/** Loads the overlay settings once and keeps the server status live (push events). */
export function useOverlayStream(enabled: boolean) {
  useEffect(() => {
    if (!enabled) return;
    let disposed = false;
    let unlisten: (() => void) | undefined;

    void (async () => {
      const un = await listen<OverlayStatus>("overlay-state", ({ payload }) => {
        useOverlay.getState().setStatus(payload);
      });
      if (disposed) {
        un();
        return;
      }
      unlisten = un;
      await useOverlay.getState().load();
    })().catch((e) => console.error("Overlay state unavailable", e));

    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [enabled]);
}
