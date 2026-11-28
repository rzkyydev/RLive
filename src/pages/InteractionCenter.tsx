import { useState } from "react";
import { PageHeader } from "../components/PageHeader";
import { Panel } from "../components/Panel";
import { RuleEditor } from "../components/RuleEditor";
import { Toggle } from "../components/Toggle";
import { api } from "../lib/api";
import { newRule, STATUS_TEXT, summarizeRule, type ExecStatus, type Rule } from "../lib/interaction";
import { useInteraction } from "../stores/interactionStore";

const STATUS_TONE: Record<ExecStatus, string> = {
  running: "border-accent/50 text-accent",
  succeeded: "border-ok/50 text-ok",
  failed: "border-live/50 text-live",
  skipped: "border-line-strong text-faint",
};

const time = new Intl.DateTimeFormat(undefined, { hour: "2-digit", minute: "2-digit", second: "2-digit", hour12: false });
const message = (e: unknown) => (e instanceof Error ? e.message : String(e));

export default function InteractionCenter() {
  const rules = useInteraction((s) => s.rules);
  const executions = useInteraction((s) => s.executions);
  const counters = useInteraction((s) => s.counters);
  const reloadRules = useInteraction((s) => s.reloadRules);
  const [editing, setEditing] = useState<Rule | null>(null);
  const [confirmId, setConfirmId] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const run = async (action: () => Promise<unknown>, reload = true) => {
    setError(null);
    try {
      await action();
      if (reload) await reloadRules();
    } catch (e) {
      setError(message(e));
    }
  };

  const counterEntries = Object.entries(counters);

  return (
    <>
      <PageHeader
        title="Interaction Center"
        description="Decide what happens when something happens on stream: an activity, optional conditions, then actions."
        actions={
          <button type="button" className="btn btn-primary" disabled={editing !== null} onClick={() => setEditing(newRule())}>
            New rule
          </button>
        }
      />

      {error && (
        <div role="alert" className="mb-4 rounded-lg border border-live/40 bg-live/10 px-4 py-2.5">
          {error}
        </div>
      )}

      <div className="flex flex-col gap-4">
        {editing && <RuleEditor key={editing.id || "new"} initial={editing} onDone={() => setEditing(null)} />}

        <div className="grid grid-cols-4 gap-4">
          <div className="col-span-3">
            <Panel title={`Rules (${rules.length})`}>
              {rules.length === 0 ? (
                <div>
                  <p className="text-mute">No rules yet.</p>
                  <p className="mt-1 text-faint">
                    Example: when a gift named “Rose” arrives, play a sound and add its count to a counter. Actions available now:
                    play sound, speak, show alert, send WebSocket message, update counter, wait. OBS actions arrive in a later phase.
                  </p>
                </div>
              ) : (
                <ul className="-my-1">
                  {rules.map((rule) => (
                    <li key={rule.id} className="flex items-center gap-3 border-b border-line py-2.5 last:border-b-0">
                      <Toggle
                        checked={rule.enabled}
                        label={`${rule.enabled ? "Disable" : "Enable"} ${rule.name}`}
                        onChange={(enabled) => void run(() => api.setRuleEnabled(rule.id, enabled))}
                      />
                      <div className="min-w-0 flex-1">
                        <div className={`truncate font-medium ${rule.enabled ? "" : "text-faint"}`}>{rule.name}</div>
                        <div className="text-[12px] text-faint">{summarizeRule(rule)}</div>
                      </div>
                      <button type="button" className="btn" title="Runs the actions now with sample values" onClick={() => void run(() => api.runRule(rule.id), false)}>
                        Test
                      </button>
                      <button type="button" className="btn" disabled={editing !== null} onClick={() => setEditing(rule)}>
                        Edit
                      </button>
                      <button type="button" className="btn" onClick={() => void run(() => api.duplicateRule(rule.id))}>
                        Duplicate
                      </button>
                      {confirmId === rule.id ? (
                        <>
                          <button
                            type="button"
                            className="btn border-live/50 text-live"
                            onClick={() =>
                              void run(async () => {
                                setConfirmId(null);
                                await api.deleteRule(rule.id);
                              })
                            }
                          >
                            Delete
                          </button>
                          <button type="button" className="btn" onClick={() => setConfirmId(null)}>
                            Keep
                          </button>
                        </>
                      ) : (
                        <button type="button" className="btn" onClick={() => setConfirmId(rule.id)}>
                          Remove
                        </button>
                      )}
                    </li>
                  ))}
                </ul>
              )}
            </Panel>
          </div>

          <div className="flex flex-col gap-4">
            <Panel
              title="Counters"
              aside={
                <button type="button" className="btn" disabled={counterEntries.length === 0} onClick={() => void run(() => api.resetCounters(), false)}>
                  Reset
                </button>
              }
            >
              {counterEntries.length === 0 ? (
                <p className="text-faint">No counters yet. A rule creates one with “Update counter”. They reset when RLive closes.</p>
              ) : (
                <ul>
                  {counterEntries.map(([name, value]) => (
                    <li key={name} className="flex justify-between gap-3 py-1">
                      <span className="truncate text-mute">{name}</span>
                      <span className="font-mono">{value}</span>
                    </li>
                  ))}
                </ul>
              )}
            </Panel>
          </div>
        </div>

        <Panel title="Recent runs" aside={<span className="text-faint">Last {executions.length}</span>}>
          {executions.length === 0 ? (
            <p className="text-faint">Nothing has run yet. Use Test on a rule, or send an event from Live Events.</p>
          ) : (
            <ul className="-my-2 max-h-72 overflow-y-auto">
              {executions.map((e) => (
                <li key={e.id} className="flex items-baseline gap-3 border-b border-line py-2 last:border-b-0">
                  <span className="w-[60px] shrink-0 font-mono text-[12px] text-faint">{time.format(e.started_ms)}</span>
                  <span className={`w-[64px] shrink-0 rounded border px-1.5 text-center text-[11px] ${STATUS_TONE[e.status]}`}>{STATUS_TEXT[e.status]}</span>
                  <span className="w-44 shrink-0 truncate font-medium">{e.rule_name}</span>
                  <span className="w-40 shrink-0 truncate text-mute">{e.trigger}</span>
                  <span className="min-w-0 flex-1 truncate text-faint" title={e.message ?? undefined}>
                    {e.message}
                  </span>
                </li>
              ))}
            </ul>
          )}
        </Panel>
      </div>
    </>
  );
}
