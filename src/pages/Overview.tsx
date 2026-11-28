import { PageHeader } from "../components/PageHeader";
import { Panel } from "../components/Panel";
import { ConnectionPanel } from "../components/ConnectionPanel";
import { EventRow } from "../components/EventRow";
import { StatusDot } from "../components/StatusDot";
import { useApp } from "../stores/appStore";
import { useEvents } from "../stores/eventStore";

type ModuleStatus = "ready" | "untested" | number;

const MODULES: { name: string; status: ModuleStatus }[] = [
  { name: "Configuration and event model", status: "ready" },
  { name: "Event engine and simulator", status: "ready" },
  { name: "TikTok LIVE connector (unofficial)", status: "untested" },
  { name: "Interaction rules, sound, speech", status: 4 },
  { name: "OBS overlays", status: 5 },
  { name: "Tracker and OBS control", status: 6 },
];

const STATS = ["Comments", "Gifts", "Likes", "Follows", "Shares"];

export default function Overview() {
  const notes = useApp((s) => s.info?.notes ?? []);
  const setPage = useApp((s) => s.setPage);
  const events = useEvents((s) => s.events);
  const attention = notes.filter((n) => n.kind === "recovered" || n.kind === "repaired");

  return (
    <>
      <PageHeader title="Overview" description="Your LIVE session at a glance." />

      {attention.length > 0 && (
        <div role="status" className="mb-4 flex items-center justify-between gap-3 rounded-lg border border-warn/40 bg-warn/10 px-4 py-2.5">
          <span>Some configuration files were repaired or restored at startup.</span>
          <button type="button" className="btn" onClick={() => setPage("settings")}>
            Review details
          </button>
        </div>
      )}

      <div className="grid grid-cols-3 gap-4">
        <div className="col-span-2 flex flex-col gap-4">
          <ConnectionPanel />

          <Panel
            title="Recent events"
            aside={
              <button type="button" className="btn" onClick={() => setPage("live-events")}>
                Open feed
              </button>
            }
          >
            {events.length === 0 ? (
              <p className="text-mute">No events yet. Send one from the simulator on the Live Events page.</p>
            ) : (
              <div className="-mx-4 -my-4">
                {events.slice(0, 6).map((e) => (
                  <div key={e.id} className="h-8">
                    <EventRow event={e} />
                  </div>
                ))}
              </div>
            )}
          </Panel>

          <Panel title="Session statistics">
            <div className="grid grid-cols-5 gap-3">
              {STATS.map((label) => (
                <div key={label}>
                  <div className="text-[18px] font-semibold text-faint">—</div>
                  <div className="text-mute">{label}</div>
                </div>
              ))}
            </div>
            <p className="mt-3 text-faint">Session totals arrive with the Tracker in Phase 6.</p>
          </Panel>
        </div>

        <div className="flex flex-col gap-4">
          <Panel title="Quick actions">
            <div className="flex flex-col gap-2">
              <button type="button" className="btn justify-start" onClick={() => document.getElementById("connection-username")?.focus()}>
                Connect to LIVE
              </button>
              <button type="button" className="btn justify-start" onClick={() => setPage("live-events")}>
                Send a test event
              </button>
            </div>
          </Panel>

          <Panel title="Build status">
            <ul className="flex flex-col gap-2">
              {MODULES.map((m) => (
                <li key={m.name} className="flex items-start gap-2">
                  <span className="mt-1.5">
                    <StatusDot tone={m.status === "ready" ? "ok" : m.status === "untested" ? "warn" : "idle"} />
                  </span>
                  <span className="min-w-0 flex-1">{m.name}</span>
                  <span className="shrink-0 text-faint">
                    {m.status === "ready" ? "Ready" : m.status === "untested" ? "Untested" : `Phase ${m.status}`}
                  </span>
                </li>
              ))}
            </ul>
          </Panel>
        </div>
      </div>
    </>
  );
}
