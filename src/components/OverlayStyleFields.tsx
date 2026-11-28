import { ANIMATIONS, POSITIONS, type Animation, type Appearance, type Position } from "../lib/overlay";

const num = (v: string, fallback: number) => (v.trim() === "" || Number.isNaN(Number(v)) ? fallback : Number(v));

/** Font, size, colours, position, animation, duration and maximum visible items. */
export function OverlayStyleFields({ style, onChange }: { style: Appearance; onChange: (next: Appearance) => void }) {
  const set = <K extends keyof Appearance>(key: K, value: Appearance[K]) => onChange({ ...style, [key]: value });
  return (
    <div className="grid grid-cols-3 gap-x-4 gap-y-3">
      <label className="block">
        <span className="mb-1 block text-mute">Font</span>
        <input className="input" value={style.font_family} maxLength={60} onChange={(e) => set("font_family", e.target.value)} />
      </label>
      <label className="block">
        <span className="mb-1 block text-mute">Font size (12–96)</span>
        <input className="input" inputMode="numeric" value={style.font_size} onChange={(e) => set("font_size", Math.trunc(num(e.target.value, 28)))} />
      </label>
      <label className="block">
        <span className="mb-1 block text-mute">Position</span>
        <select className="input" value={style.position} onChange={(e) => set("position", e.target.value as Position)}>
          {POSITIONS.map((p) => (
            <option key={p.id} value={p.id}>
              {p.label}
            </option>
          ))}
        </select>
      </label>
      <label className="block">
        <span className="mb-1 block text-mute">Text colour</span>
        <input className="input p-1" type="color" value={style.text_color} onChange={(e) => set("text_color", e.target.value)} />
      </label>
      <label className="block">
        <span className="mb-1 block text-mute">Background colour</span>
        <input className="input p-1" type="color" value={style.background_color} onChange={(e) => set("background_color", e.target.value)} />
      </label>
      <label className="block">
        <span className="mb-1 block text-mute">Background opacity (0–100)</span>
        <input className="input" inputMode="numeric" value={style.background_opacity} onChange={(e) => set("background_opacity", Math.trunc(num(e.target.value, 55)))} />
      </label>
      <label className="block">
        <span className="mb-1 block text-mute">Animation</span>
        <select className="input" value={style.animation} onChange={(e) => set("animation", e.target.value as Animation)}>
          {ANIMATIONS.map((a) => (
            <option key={a.id} value={a.id}>
              {a.label}
            </option>
          ))}
        </select>
      </label>
      <label className="block">
        <span className="mb-1 block text-mute">Shown for (seconds, 1–60)</span>
        <input
          className="input"
          type="number"
          min={1}
          max={60}
          step={0.5}
          value={style.duration_ms / 1000}
          onChange={(e) => set("duration_ms", Math.round(num(e.target.value, 8) * 1000))}
        />
      </label>
      <label className="block">
        <span className="mb-1 block text-mute">Most items at once (1–30)</span>
        <input className="input" inputMode="numeric" value={style.max_visible} onChange={(e) => set("max_visible", Math.trunc(num(e.target.value, 8)))} />
      </label>
    </div>
  );
}
