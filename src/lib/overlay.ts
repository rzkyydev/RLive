// Mirrors src-tauri/src/overlay/{config,hub}.rs. Keep in sync.

export type Position = "top_left" | "top_right" | "bottom_left" | "bottom_right" | "center";
export type Animation = "fade" | "slide" | "pop" | "none";

export interface Appearance {
  font_family: string;
  font_size: number;
  text_color: string;
  background_color: string;
  background_opacity: number;
  position: Position;
  animation: Animation;
  duration_ms: number;
  max_visible: number;
}

export interface AlertTemplate {
  enabled: boolean;
  title: string;
  text: string;
  /** Likes only. */
  min_count: number;
}

export interface OverlayConfig {
  port: number;
  /** Secret carried by every overlay URL. Cannot be edited. */
  token: string;
  chat: { enabled: boolean; show_avatars: boolean; style: Appearance };
  alerts: {
    style: Appearance;
    gift: AlertTemplate;
    follow: AlertTemplate;
    share: AlertTemplate;
    like: AlertTemplate;
  };
}

export interface OverlayStatus {
  running: boolean;
  port: number;
  error: string | null;
  chat_clients: number;
  alerts_clients: number;
  custom_clients: number;
}

export const POSITIONS: { id: Position; label: string }[] = [
  { id: "top_left", label: "Top left" },
  { id: "top_right", label: "Top right" },
  { id: "bottom_left", label: "Bottom left" },
  { id: "bottom_right", label: "Bottom right" },
  { id: "center", label: "Center" },
];

export const ANIMATIONS: { id: Animation; label: string }[] = [
  { id: "fade", label: "Fade" },
  { id: "slide", label: "Slide" },
  { id: "pop", label: "Pop" },
  { id: "none", label: "None" },
];

export type OverlayKind = "chat" | "alerts";

export function overlayUrl(kind: OverlayKind, config: OverlayConfig, port: number): string {
  return `http://127.0.0.1:${port}/overlay/${kind}?token=${config.token}`;
}

export function customSocketUrl(config: OverlayConfig, port: number): string {
  return `ws://127.0.0.1:${port}/ws/custom?token=${config.token}`;
}

export type TestKind = "chat" | "gift" | "follow" | "like" | "share";
