import { useEffect, type ComponentType } from "react";
import { Sidebar } from "../components/Sidebar";
import InteractionCenter from "../pages/InteractionCenter";
import LiveEvents from "../pages/LiveEvents";
import OverlayStudio from "../pages/OverlayStudio";
import Overview from "../pages/Overview";
import Settings from "../pages/Settings";
import Soundboard from "../pages/Soundboard";
import Tracker from "../pages/Tracker";
import { useConnectionStream } from "../hooks/useConnectionStream";
import { useEventStream } from "../hooks/useEventStream";
import { useInteractionStream } from "../hooks/useInteractionStream";
import { useOverlayStream } from "../hooks/useOverlayStream";
import { useApp } from "../stores/appStore";
import { useEvents } from "../stores/eventStore";
import type { PageId } from "./nav";

const PAGES: Record<PageId, ComponentType> = {
  overview: Overview,
  "live-events": LiveEvents,
  "interaction-center": InteractionCenter,
  "overlay-studio": OverlayStudio,
  soundboard: Soundboard,
  tracker: Tracker,
  settings: Settings,
};

export default function App() {
  const status = useApp((s) => s.status);
  const error = useApp((s) => s.error);
  const notice = useApp((s) => s.notice);
  const page = useApp((s) => s.page);
  const init = useApp((s) => s.init);
  const dismissNotice = useApp((s) => s.dismissNotice);
  const feedLimit = useApp((s) => s.settings?.limits.max_feed_events);
  const setLimit = useEvents((s) => s.setLimit);

  useEffect(() => {
    void init();
  }, [init]);

  useEventStream(status === "ready");
  useConnectionStream(status === "ready");
  useInteractionStream(status === "ready");
  useOverlayStream(status === "ready");
  useEffect(() => {
    if (feedLimit !== undefined) setLimit(feedLimit);
  }, [feedLimit, setLimit]);

  const Page = PAGES[page];

  return (
    <div className="flex h-full">
      <Sidebar />
      <main className="min-w-0 flex-1 overflow-y-auto">
        <div className="mx-auto max-w-5xl px-8 py-6">
          {notice && (
            <div role="alert" className="mb-4 flex items-center justify-between gap-3 rounded-lg border border-live/40 bg-live/10 px-4 py-2.5">
              <span>{notice}</span>
              <button type="button" className="btn" onClick={dismissNotice}>
                Dismiss
              </button>
            </div>
          )}
          {status === "loading" && <p className="text-mute">Loading…</p>}
          {status === "error" && (
            <div role="alert" className="rounded-lg border border-live/40 bg-live/10 p-4">
              <h1 className="text-[15px] font-semibold">RLive could not start</h1>
              <p className="selectable mt-1 text-mute">{error}</p>
              <button type="button" className="btn mt-3" onClick={() => void init()}>
                Try again
              </button>
            </div>
          )}
          {status === "ready" && <Page />}
        </div>
      </main>
    </div>
  );
}
