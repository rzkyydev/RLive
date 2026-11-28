import { PageHeader } from "./PageHeader";
import { Panel } from "./Panel";

/** Honest placeholder for pages whose backend does not exist yet. Shows no fake data. */
export function Planned({
  title,
  description,
  phase,
  summary,
  includes,
}: {
  title: string;
  description: string;
  phase: number;
  summary: string;
  includes: string[];
}) {
  return (
    <>
      <PageHeader title={title} description={description} />
      <Panel>
        <div className="flex items-center gap-2">
          <span className="rounded border border-line-strong px-1.5 py-0.5 text-[11px] text-mute">
            Phase {phase}
          </span>
          <h2 className="text-[14px] font-semibold">Not available yet</h2>
        </div>
        <p className="mt-2 max-w-[62ch] text-mute">{summary}</p>
        <ul className="mt-3 list-disc space-y-1 pl-5 text-mute marker:text-faint">
          {includes.map((item) => (
            <li key={item}>{item}</li>
          ))}
        </ul>
      </Panel>
    </>
  );
}
