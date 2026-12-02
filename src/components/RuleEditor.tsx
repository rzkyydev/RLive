import { useState } from "react";
import { api } from "../lib/api";
import {
  ACTIVITIES,
  CONDITION_LABEL,
  INTERACTION_LABEL,
  PLACEHOLDER_HELP,
  conditionTypesFor,
  newCondition,
  newInteraction,
  type Activity,
  type Condition,
  type ConditionType,
  type CounterAction,
  type CounterUnit,
  type Interaction,
  type InteractionType,
  type Rule,
} from "../lib/interaction";
import { useInteraction } from "../stores/interactionStore";
import { Panel } from "./Panel";

const num = (v: string) => (v.trim() === "" || Number.isNaN(Number(v)) ? 0 : Number(v));
const move = <T,>(list: T[], from: number, to: number): T[] => {
  if (to < 0 || to >= list.length) return list;
  const next = list.slice();
  const [item] = next.splice(from, 1);
  if (item !== undefined) next.splice(to, 0, item);
  return next;
};
const replaceAt = <T,>(list: T[], index: number, value: T): T[] => list.map((x, i) => (i === index ? value : x));

const INTERACTION_TYPES: InteractionType[] = ["play_sound", "speak", "show_alert", "send_websocket", "update_counter", "delay"];
const UNIT_LABEL: Record<CounterUnit, string> = {
  gift_count: "× gift count",
  like_count: "× like count",
  diamond_value: "× diamond value",
};

function ConditionRow({
  condition,
  onChange,
  onRemove,
}: {
  condition: Condition;
  onChange: (c: Condition) => void;
  onRemove: () => void;
}) {
  let fields;
  switch (condition.type) {
    case "username":
    case "gift_name":
    case "message_contains":
      fields = (
        <input className="input" value={condition.value} onChange={(e) => onChange({ ...condition, value: e.target.value })} />
      );
      break;
    case "gift_id":
      fields = (
        <input
          className="input"
          inputMode="numeric"
          value={condition.value}
          onChange={(e) => onChange({ ...condition, value: Math.max(0, Math.floor(num(e.target.value))) })}
        />
      );
      break;
    case "gift_count":
    case "like_count":
      fields = (
        <div className="flex gap-2">
          <select
            className="input w-32"
            value={condition.mode}
            onChange={(e) => onChange({ ...condition, mode: e.target.value as "at_least" | "exactly" })}
          >
            <option value="at_least">at least</option>
            <option value="exactly">exactly</option>
          </select>
          <input
            className="input"
            inputMode="numeric"
            value={condition.value}
            onChange={(e) => onChange({ ...condition, value: Math.max(0, Math.floor(num(e.target.value))) })}
          />
        </div>
      );
      break;
    case "diamond_value":
      fields = (
        <input
          className="input"
          inputMode="numeric"
          value={condition.min}
          onChange={(e) => onChange({ ...condition, min: Math.max(0, Math.floor(num(e.target.value))) })}
        />
      );
      break;
    case "keywords":
      fields = (
        <div className="flex gap-2">
          <select
            className="input w-32"
            value={condition.mode}
            onChange={(e) => onChange({ ...condition, mode: e.target.value as "any" | "all" })}
          >
            <option value="any">any of</option>
            <option value="all">all of</option>
          </select>
          <input
            className="input"
            placeholder="word, another word"
            value={condition.values.join(", ")}
            onChange={(e) => onChange({ ...condition, values: e.target.value.split(",").map((v) => v.trimStart()) })}
          />
        </div>
      );
      break;
    case "message_exact":
      fields = (
        <div className="flex items-center gap-3">
          <input className="input" value={condition.value} onChange={(e) => onChange({ ...condition, value: e.target.value })} />
          <label className="flex shrink-0 items-center gap-1.5 text-mute">
            <input
              type="checkbox"
              checked={condition.case_sensitive}
              onChange={(e) => onChange({ ...condition, case_sensitive: e.target.checked })}
            />
            match case
          </label>
        </div>
      );
      break;
  }
  return (
    <li className="grid grid-cols-[170px_1fr_auto] items-center gap-3">
      <span className="text-mute">{CONDITION_LABEL[condition.type]}</span>
      {fields}
      <button type="button" className="btn" onClick={onRemove} aria-label={`Remove condition ${CONDITION_LABEL[condition.type]}`}>
        Remove
      </button>
    </li>
  );
}

function CounterFields({ interaction, onChange }: { interaction: Extract<Interaction, { type: "update_counter" }>; onChange: (i: Interaction) => void }) {
  const set = (action: CounterAction) => onChange({ ...interaction, action });
  const action = interaction.action;
  return (
    <div className="flex flex-wrap gap-2">
      <input
        className="input w-40"
        placeholder="counter name"
        value={interaction.counter}
        onChange={(e) => onChange({ ...interaction, counter: e.target.value })}
      />
      <select
        className="input w-28"
        value={action.op}
        onChange={(e) => {
          const op = e.target.value;
          set(op === "add" ? { op: "add", amount: 1, per: null } : op === "set" ? { op: "set", value: 0 } : { op: "reset" });
        }}
      >
        <option value="add">add</option>
        <option value="set">set to</option>
        <option value="reset">reset</option>
      </select>
      {action.op === "add" && (
        <>
          <input
            className="input w-24"
            inputMode="numeric"
            value={action.amount}
            onChange={(e) => set({ ...action, amount: Math.trunc(num(e.target.value)) })}
          />
          <select
            className="input w-40"
            value={action.per ?? ""}
            onChange={(e) => set({ ...action, per: (e.target.value || null) as CounterUnit | null })}
          >
            <option value="">each time</option>
            {(Object.keys(UNIT_LABEL) as CounterUnit[]).map((u) => (
              <option key={u} value={u}>
                {UNIT_LABEL[u]}
              </option>
            ))}
          </select>
        </>
      )}
      {action.op === "set" && (
        <input
          className="input w-24"
          inputMode="numeric"
          value={action.value}
          onChange={(e) => set({ ...action, value: Math.trunc(num(e.target.value)) })}
        />
      )}
    </div>
  );
}

export function RuleEditor({ initial, onDone }: { initial: Rule; onDone: () => void }) {
  const sounds = useInteraction((s) => s.sounds);
  const tts = useInteraction((s) => s.tts);
  const reloadRules = useInteraction((s) => s.reloadRules);
  const [draft, setDraft] = useState<Rule>(initial);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const isNew = initial.id === "";
  const available = conditionTypesFor(draft.activity).filter((t) => !draft.conditions.some((c) => c.type === t));
  const changeActivity = (activity: Activity) => {
    const allowed = conditionTypesFor(activity);
    setDraft({ ...draft, activity, conditions: draft.conditions.filter((c) => allowed.includes(c.type)) });
  };

  const save = async () => {
    setBusy(true);
    setError(null);
    try {
      await api.saveRule(draft);
      await reloadRules();
      onDone();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Panel title={isNew ? "New rule" : "Edit rule"}>
      <div className="flex flex-col gap-5">
        <div className="grid grid-cols-2 gap-3">
          <label>
            <span className="mb-1 block text-mute">Name</span>
            <input className="input" value={draft.name} maxLength={80} onChange={(e) => setDraft({ ...draft, name: e.target.value })} />
          </label>
          <label>
            <span className="mb-1 block text-mute">When this happens</span>
            <select className="input" value={draft.activity} onChange={(e) => changeActivity(e.target.value as Activity)}>
              {ACTIVITIES.map((a) => (
                <option key={a.id} value={a.id}>
                  {a.label}
                </option>
              ))}
            </select>
          </label>
        </div>

        {draft.activity !== "manual_trigger" && (
          <section aria-label="Conditions">
            <h3 className="mb-2 font-semibold">Only if all of these are true</h3>
            {draft.conditions.length === 0 && <p className="mb-2 text-faint">No conditions: every matching event triggers this rule.</p>}
            <ul className="flex flex-col gap-2">
              {draft.conditions.map((c, i) => (
                <ConditionRow
                  key={c.type}
                  condition={c}
                  onChange={(next) => setDraft({ ...draft, conditions: replaceAt(draft.conditions, i, next) })}
                  onRemove={() => setDraft({ ...draft, conditions: draft.conditions.filter((_, k) => k !== i) })}
                />
              ))}
            </ul>
            {available.length > 0 && (
              <select
                className="input mt-2 w-56"
                value=""
                aria-label="Add a condition"
                onChange={(e) => {
                  if (e.target.value) setDraft({ ...draft, conditions: [...draft.conditions, newCondition(e.target.value as ConditionType)] });
                }}
              >
                <option value="">+ Add condition…</option>
                {available.map((t) => (
                  <option key={t} value={t}>
                    {CONDITION_LABEL[t]}
                  </option>
                ))}
              </select>
            )}
          </section>
        )}

        <section aria-label="Actions">
          <h3 className="mb-2 font-semibold">Then do this, in order</h3>
          {draft.interactions.length === 0 && <p className="mb-2 text-faint">Add at least one action.</p>}
          <ol className="flex flex-col gap-2">
            {draft.interactions.map((interaction, i) => {
              const update = (next: Interaction) => setDraft({ ...draft, interactions: replaceAt(draft.interactions, i, next) });
              return (
                <li key={i} className="grid grid-cols-[130px_1fr_auto] items-center gap-3 rounded-md border border-line bg-bg/40 p-2.5">
                  <span className="font-medium leading-tight">{INTERACTION_LABEL[interaction.type]}</span>
                  <div className="min-w-0">
                    {interaction.type === "play_sound" &&
                      (sounds.length === 0 ? (
                        <span className="text-warn">Import a sound on the Soundboard first.</span>
                      ) : (
                        <select className="input" value={interaction.sound_id} onChange={(e) => update({ ...interaction, sound_id: e.target.value })}>
                          <option value="">Choose a sound…</option>
                          {sounds.map((s) => (
                            <option key={s.id} value={s.id}>
                              {s.name}
                            </option>
                          ))}
                        </select>
                      ))}
                    {interaction.type === "speak" && (
                      <>
                        <input className="input" value={interaction.text} maxLength={300} onChange={(e) => update({ ...interaction, text: e.target.value })} />
                        <span className="mt-1 block text-[12px] text-faint">
                          You can use {PLACEHOLDER_HELP}.
                          {tts && !tts.available && <span className="text-warn"> No speech engine is available on this system, so this action will fail when it runs.</span>}
                        </span>
                      </>
                    )}
                    {interaction.type === "show_alert" && (
                      <>
                        <div className="flex gap-2">
                          <input className="input w-48" placeholder="title" value={interaction.title} maxLength={80} onChange={(e) => update({ ...interaction, title: e.target.value })} />
                          <input className="input" placeholder="text" value={interaction.text} maxLength={160} onChange={(e) => update({ ...interaction, text: e.target.value })} />
                        </div>
                        <span className="mt-1 block text-[12px] text-faint">
                          Appears on the alerts overlay in OBS. You can use {PLACEHOLDER_HELP}.
                        </span>
                      </>
                    )}
                    {interaction.type === "send_websocket" && (
                      <>
                        <input className="input" value={interaction.text} maxLength={300} onChange={(e) => update({ ...interaction, text: e.target.value })} />
                        <span className="mt-1 block text-[12px] text-faint">
                          Sent to your own overlay connected to the custom WebSocket (see Overlay Studio). You can use {PLACEHOLDER_HELP}.
                        </span>
                      </>
                    )}
                    {interaction.type === "update_counter" && <CounterFields interaction={interaction} onChange={update} />}
                    {interaction.type === "delay" && (
                      <div className="flex items-center gap-2">
                        <input
                          className="input w-24"
                          type="number"
                          min={0}
                          max={60}
                          step={0.1}
                          value={interaction.ms / 1000}
                          onChange={(e) => update({ ...interaction, ms: Math.min(60_000, Math.max(0, Math.round(num(e.target.value) * 1000))) })}
                        />
                        <span className="text-mute">seconds (up to 60)</span>
                      </div>
                    )}
                  </div>
                  <div className="flex gap-1">
                    <button type="button" className="btn px-2" aria-label="Move up" disabled={i === 0} onClick={() => setDraft({ ...draft, interactions: move(draft.interactions, i, i - 1) })}>
                      ↑
                    </button>
                    <button
                      type="button"
                      className="btn px-2"
                      aria-label="Move down"
                      disabled={i === draft.interactions.length - 1}
                      onClick={() => setDraft({ ...draft, interactions: move(draft.interactions, i, i + 1) })}
                    >
                      ↓
                    </button>
                    <button type="button" className="btn" onClick={() => setDraft({ ...draft, interactions: draft.interactions.filter((_, k) => k !== i) })}>
                      Remove
                    </button>
                  </div>
                </li>
              );
            })}
          </ol>
          <select
            className="input mt-2 w-56"
            value=""
            aria-label="Add an action"
            onChange={(e) => {
              if (e.target.value) {
                const type = e.target.value as InteractionType;
                setDraft({ ...draft, interactions: [...draft.interactions, newInteraction(type, sounds[0]?.id ?? "")] });
              }
            }}
          >
            <option value="">+ Add action…</option>
            {INTERACTION_TYPES.map((t) => (
              <option key={t} value={t}>
                {INTERACTION_LABEL[t]}
              </option>
            ))}
          </select>
        </section>

        {draft.activity !== "manual_trigger" && (
          <label className="max-w-xs">
            <span className="mb-1 block text-mute">Wait between runs (seconds, 0 = no limit)</span>
            <input
              className="input"
              inputMode="numeric"
              value={Math.round(draft.cooldown_ms / 1000)}
              onChange={(e) => setDraft({ ...draft, cooldown_ms: Math.min(3600, Math.max(0, Math.floor(num(e.target.value)))) * 1000 })}
            />
            <span className="mt-1 block text-faint">Useful for likes, which can arrive many times a second.</span>
          </label>
        )}

        {error && (
          <p role="alert" className="text-live">
            {error}
          </p>
        )}

        <div className="flex gap-2">
          <button type="button" className="btn btn-primary" disabled={busy} onClick={() => void save()}>
            {busy ? "Saving…" : "Save rule"}
          </button>
          <button type="button" className="btn" disabled={busy} onClick={onDone}>
            Cancel
          </button>
        </div>
      </div>
    </Panel>
  );
}
