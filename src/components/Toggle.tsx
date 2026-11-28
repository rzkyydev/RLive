export function Toggle({
  checked,
  onChange,
  label,
  disabled = false,
}: {
  checked: boolean;
  onChange: (next: boolean) => void;
  label: string;
  disabled?: boolean;
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      disabled={disabled}
      onClick={() => onChange(!checked)}
      className={`relative h-5 w-9 shrink-0 rounded-full border transition-colors disabled:opacity-50 ${
        checked ? "border-accent/60 bg-accent/30" : "border-line-strong bg-bg"
      }`}
    >
      <span
        className={`absolute top-0.5 size-3.5 rounded-full transition-all ${
          checked ? "left-[18px] bg-accent" : "left-0.5 bg-faint"
        }`}
      />
    </button>
  );
}
