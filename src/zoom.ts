import { getCurrentWebview } from "@tauri-apps/api/webview";

/** The whole window's zoom (terminal, notes, sessions alike), kept between launches. */
const KEY = "marq.zoom";
const STEPS = [0.5, 0.67, 0.75, 0.8, 0.9, 1, 1.1, 1.25, 1.5, 1.75, 2, 2.5, 3];

export function loadZoom(): number {
  const v = Number(localStorage.getItem(KEY));
  return STEPS.includes(v) ? v : 1;
}

export function applyZoom(z: number) {
  if (z === 1) localStorage.removeItem(KEY);
  else localStorage.setItem(KEY, String(z));
  getCurrentWebview().setZoom(z).catch(() => {});
}

/** The next step up (`1`) or down (`-1`) from `z`. */
export function stepZoom(z: number, dir: 1 | -1): number {
  const i = STEPS.indexOf(z);
  const at = i >= 0 ? i : STEPS.indexOf(1);
  return STEPS[Math.min(STEPS.length - 1, Math.max(0, at + dir))];
}
