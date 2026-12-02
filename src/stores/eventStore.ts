import { create } from "zustand";
import type { ConnectorStats } from "../lib/connection";
import type { EngineStats, LiveEvent } from "../lib/events";

const EMPTY_STATS: EngineStats = { received: 0, delivered: 0, duplicates: 0, dropped: 0 };
const EMPTY_CONNECTOR: ConnectorStats = { emitted: 0, overflow: 0, unmapped: 0, invalid: 0 };

interface EventStore {
  /** Newest first, capped at `limit`. */
  events: LiveEvent[];
  ids: Set<string>;
  stats: EngineStats;
  connector: ConnectorStats;
  limit: number;
  setLimit: (limit: number) => void;
  /** Adds a batch (oldest first, as sent by the backend); ids already present are ignored. */
  ingest: (batch: LiveEvent[], stats: EngineStats, connector: ConnectorStats) => void;
  /** Replaces everything with an authoritative snapshot (oldest first). */
  replace: (snapshot: LiveEvent[], stats: EngineStats, connector: ConnectorStats) => void;
  clear: () => void;
}

function cap(events: LiveEvent[], ids: Set<string>, limit: number): LiveEvent[] {
  if (events.length <= limit) return events;
  for (const dropped of events.slice(limit)) ids.delete(dropped.id);
  return events.slice(0, limit);
}

export const useEvents = create<EventStore>((set, get) => ({
  events: [],
  ids: new Set(),
  stats: EMPTY_STATS,
  connector: EMPTY_CONNECTOR,
  limit: 500,

  setLimit: (limit) => {
    const { events, ids } = get();
    set({ limit, events: cap(events, ids, limit) });
  },

  ingest: (batch, stats, connector) => {
    const { events, ids, limit } = get();
    const fresh = batch.filter((e) => !ids.has(e.id)).reverse();
    if (fresh.length === 0) {
      set({ stats, connector });
      return;
    }
    for (const e of fresh) ids.add(e.id);
    set({ events: cap([...fresh, ...events], ids, limit), stats, connector });
  },

  replace: (snapshot, stats, connector) => {
    const { limit } = get();
    const events = snapshot.slice().reverse();
    const ids = new Set(events.map((e) => e.id));
    set({ events: cap(events, ids, limit), ids, stats, connector });
  },

  clear: () => set({ events: [], ids: new Set() }),
}));
