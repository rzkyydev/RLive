import { listen } from "@tauri-apps/api/event";
import { useEffect } from "react";
import type { InteractionSnapshot } from "../lib/interaction";
import { useInteraction } from "../stores/interactionStore";

/** Loads rules/sounds once and keeps the execution log and counters live (push events). */
export function useInteractionStream(enabled: boolean) {
  useEffect(() => {
    if (!enabled) return;
    let disposed = false;
    let unlisten: (() => void) | undefined;

    void (async () => {
      const un = await listen<InteractionSnapshot>("interaction-state", ({ payload }) => {
        useInteraction.getState().applySnapshot(payload);
      });
      if (disposed) {
        un();
        return;
      }
      unlisten = un;
      await useInteraction.getState().load();
    })().catch((e) => console.error("Interaction state unavailable", e));

    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [enabled]);
}
