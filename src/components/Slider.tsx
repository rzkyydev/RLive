import { useEffect, useState } from "react";

/** 0-100 slider that only reports a value when the user lets go (no save per pixel). */
export function Slider({
  value,
  onCommit,
  label,
  className = "",
}: {
  value: number;
  onCommit: (value: number) => void;
  label: string;
  className?: string;
}) {
  const [local, setLocal] = useState(value);
  useEffect(() => setLocal(value), [value]);
  const commit = () => {
    if (local !== value) onCommit(local);
  };
  return (
    <div className={`flex items-center gap-2 ${className}`}>
      <input
        type="range"
        min={0}
        max={100}
        value={local}
        aria-label={label}
        onChange={(e) => setLocal(Number(e.target.value))}
        onPointerUp={commit}
        onKeyUp={commit}
        onBlur={commit}
        className="h-1.5 min-w-0 flex-1 cursor-pointer accent-[var(--color-accent)]"
      />
      <span className="w-9 shrink-0 text-right font-mono text-[12px] text-mute">{local}%</span>
    </div>
  );
}
