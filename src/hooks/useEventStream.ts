import { listen } from "@tauri-apps/api/event";
import { useEffect } from "react";
import { api } from "../lib/api";
import type { StreamPayload } from "../lib/events";
import { useEvents } from "../stores/eventStore";

/**
 * Subscribes to the backend event stream for as long as the app is mounted.
 * Order matters: listen first, then load the snapshot; batches that arrive meanwhile are
 * queued and applied afterwards (the store ignores ids it already has).
 */
export function useEventStream(enabled: boolean) {
  useEffect(() => {
    if (!enabled) return;
    let disposed = false;
    let unlisten: (() => void) | undefined;
    let syncing = true;
    let queued: StreamPayload[] = [];

    const apply = (p: StreamPayload) => useEvents.getState().ingest(p.events, p.stats, p.connector);

    const sync = async () => {
      syncing = true;
      try {
        const snapshot = await api.eventSnapshot();
        if (disposed) return;
        useEvents.getState().replace(snapshot.events, snapshot.stats, snapshot.connector);
      } catch (e) {
        console.error("Could not load the event snapshot", e);
      } finally {
        syncing = false;
        const pending = queued;
        queued = [];
        if (!disposed) pending.forEach(apply);
      }
    };

    void (async () => {
      const un = await listen<StreamPayload>("live-events", ({ payload }) => {
        if (syncing) {
          queued.push(payload);
        } else if (payload.resync) {
          queued.push(payload);
          void sync();
        } else {
          apply(payload);
        }
      });
      if (disposed) {
        un();
        return;
      }
      unlisten = un;
      await sync();
    })().catch((e) => console.error("Event stream unavailable", e));

    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [enabled]);
}
