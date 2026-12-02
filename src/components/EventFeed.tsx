import { useMemo, useState } from "react";
import { api } from "../lib/api";
import { EVENT_LABEL, EVENT_TYPES, type EventType } from "../lib/events";
import { useEvents } from "../stores/eventStore";
import { EventRow } from "./EventRow";
import { Panel } from "./Panel";
import { VirtualList } from "./VirtualList";

const ROW_HEIGHT = 32;

export function EventFeed() {
  const events = useEvents((s) => s.events);
  const stats = useEvents((s) => s.stats);
  const connector = useEvents((s) => s.connector);
  const limit = useEvents((s) => s.limit);
  const clear = useEvents((s) => s.clear);
  const [hidden, setHidden] = useState<Set<EventType>>(new Set());
  const [error, setError] = useState<string | null>(null);

  const visible = useMemo(
    () => (hidden.size === 0 ? events : events.filter((e) => !hidden.has(e.kind.type))),
    [events, hidden],
  );

  const toggle = (type: EventType) => {
    const next = new Set(hidden);
    if (next.has(type)) next.delete(type);
    else next.add(type);
    setHidden(next);
  };

  const onClear = async () => {
    try {
      await api.clearEvents();
      clear();
      setError(null);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  };

  return (
    <Panel
      title="Event feed"
      aside={
        <button type="button" className="btn" disabled={events.length === 0} onClick={() => void onClear()}>
          Clear
        </button>
      }
    >
      <div className="-mx-4 -my-4">
        <div className="flex flex-wrap items-center gap-1.5 border-b border-line px-4 py-2.5" role="group" aria-label="Filter by type">
          {EVENT_TYPES.map((type) => (
            <button
              key={type}
              type="button"
              aria-pressed={!hidden.has(type)}
              onClick={() => toggle(type)}
              className={`h-6 rounded-md border px-2 text-[12px] transition-colors ${
                hidden.has(type) ? "border-line text-faint line-through" : "border-line-strong text-mute hover:text-ink"
              }`}
            >
              {EVENT_LABEL[type]}
            </button>
          ))}
        </div>

        {visible.length === 0 ? (
          <div className="flex h-[max(220px,calc(100vh-520px))] items-center justify-center px-6 text-center text-mute">
            {events.length === 0
              ? "No events yet. Send one from the simulator above."
              : "Every event type is hidden by the filter."}
          </div>
        ) : (
          <VirtualList
            className="h-[max(220px,calc(100vh-520px))]"
            items={visible}
            rowHeight={ROW_HEIGHT}
            getKey={(e) => e.id}
            renderRow={(e) => <EventRow event={e} />}
          />
        )}

        <div className="flex flex-wrap items-center justify-between gap-2 border-t border-line px-4 py-2 text-[12px] text-faint">
          <span>
            Showing {visible.length} of {events.length} (keeps the latest {limit})
          </span>
          <span title="Counted since the app started. Connector skipped = unrecognised, invalid or dropped messages from TikTok.">
            Received {stats.received} · Duplicates {stats.duplicates} · Dropped {stats.dropped}
            {connector.unmapped + connector.invalid + connector.overflow > 0 &&
              ` · Connector skipped ${connector.unmapped + connector.invalid + connector.overflow}`}
          </span>
        </div>
        {error && (
          <div role="alert" className="border-t border-line px-4 py-2 text-live">
            {error}
          </div>
        )}
      </div>
    </Panel>
  );
}
