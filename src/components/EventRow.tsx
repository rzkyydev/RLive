import { memo } from "react";
import { describeEvent, EVENT_LABEL, type EventType, type LiveEvent } from "../lib/events";

const TONE: Record<EventType, string> = {
  chat: "border-line-strong text-mute",
  gift: "border-warn/50 text-warn",
  follow: "border-ok/50 text-ok",
  like: "border-line-strong text-mute",
  share: "border-accent/40 text-accent",
  join: "border-line-strong text-faint",
  room_status: "border-live/50 text-live",
};

const time = new Intl.DateTimeFormat(undefined, { hour: "2-digit", minute: "2-digit", second: "2-digit", hour12: false });

/** One feed row. Fixed height; all text is rendered as plain text (React escapes it). */
export const EventRow = memo(function EventRow({ event }: { event: LiveEvent }) {
  const type = event.kind.type;
  return (
    <div className="flex h-full items-center gap-3 border-b border-line px-3">
      <span className="w-[60px] shrink-0 font-mono text-[12px] text-faint">{time.format(event.timestamp_ms)}</span>
      <span className={`w-[58px] shrink-0 rounded border px-1.5 text-center text-[11px] ${TONE[type]}`}>
        {EVENT_LABEL[type]}
      </span>
      <span className="w-[130px] shrink-0 truncate font-medium">{event.user ? `@${event.user.username}` : "Room"}</span>
      <span className="min-w-0 flex-1 truncate text-mute" title={describeEvent(event)}>
        {describeEvent(event)}
      </span>
      {event.source === "simulator" && <span className="shrink-0 text-[11px] text-faint">sim</span>}
    </div>
  );
});
