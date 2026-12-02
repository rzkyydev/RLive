import { listen as tauriListen } from "@tauri-apps/api/event";

/** True inside the Tauri desktop window, false in a plain browser (`npm run web`). */
export const isTauri: boolean = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

export type Unlisten = () => void;
export type Listener<T> = (event: { payload: T }) => void;

/**
 * Subscribes to a backend push event. In the desktop app this is Tauri's `listen`; in a plain
 * browser it subscribes to the simulated backend (loaded lazily, never part of the desktop bundle path).
 */
export function listen<T>(event: string, handler: Listener<T>): Promise<Unlisten> {
  if (isTauri) return tauriListen<T>(event, handler);
  return import("./mock/backend").then((m) => m.mockListen<T>(event, handler));
}
