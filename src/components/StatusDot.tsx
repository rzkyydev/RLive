const tones = {
  idle: "bg-faint",
  live: "bg-live",
  ok: "bg-ok",
  warn: "bg-warn",
} as const;

export function StatusDot({ tone }: { tone: keyof typeof tones }) {
  return <span className={`inline-block size-2 shrink-0 rounded-full ${tones[tone]}`} aria-hidden="true" />;
}
