import type { IconName } from "../lib/icons";

export type PageId =
  | "overview"
  | "live-events"
  | "interaction-center"
  | "overlay-studio"
  | "soundboard"
  | "tracker"
  | "settings";

export const NAV: { id: PageId; label: string; icon: IconName }[] = [
  { id: "overview", label: "Overview", icon: "overview" },
  { id: "live-events", label: "Live Events", icon: "events" },
  { id: "interaction-center", label: "Interaction Center", icon: "interactions" },
  { id: "overlay-studio", label: "Overlay Studio", icon: "overlay" },
  { id: "soundboard", label: "Soundboard", icon: "soundboard" },
  { id: "tracker", label: "Tracker", icon: "tracker" },
  { id: "settings", label: "Settings", icon: "settings" },
];
