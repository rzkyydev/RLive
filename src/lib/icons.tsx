const paths = {
  overview: ["M4 4h6v6H4z", "M14 4h6v6h-6z", "M4 14h6v6H4z", "M14 14h6v6h-6z"],
  events: ["M3 12h4l3-8 4 16 3-8h4"],
  interactions: ["M13 2 4 14h7l-1 8 9-12h-7z"],
  overlay: ["m12 3 9 5-9 5-9-5z", "m3 13 9 5 9-5"],
  soundboard: ["M4 9v6h4l5 4V5L8 9z", "M16.5 8.5a5 5 0 0 1 0 7"],
  tracker: ["M5 20V10", "M12 20V4", "M19 20v-7"],
  settings: ["M4 7h8", "M18 7h2", "M4 17h2", "M12 17h8", "M15 5v4h3V5z", "M6 15v4h3v-4z"],
  chevronLeft: ["m15 6-6 6 6 6"],
  chevronRight: ["m9 6 6 6-6 6"],
  copy: ["M9 9h10v10H9z", "M5 15V5h10"],
} as const;

export type IconName = keyof typeof paths;

export function Icon({ name, size = 16 }: { name: IconName; size?: number }) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.7}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      className="shrink-0"
    >
      {paths[name].map((d) => (
        <path key={d} d={d} />
      ))}
    </svg>
  );
}
