/**
 * Where you have been, per vault: the tabs shown, to step back and forward through like a browser, and the
 * sessions looked at, for ⌘P.
 */
export type Visit = { key: string };

export type NavHistory<T extends Visit> = {
  vault: string | null;
  /** Oldest first. Each keeps enough of its tab to open it again. */
  entries: T[];
  /** The entry shown. */
  at: number;
  /** Session ids, the last one looked at first. */
  seen: string[];
};

const KEEP = 50;
const storageKey = (vault: string) => `marq.nav:${vault}`;

export function loadHistory<T extends Visit>(vault: string | null): NavHistory<T> {
  const none = { vault, entries: [], at: -1, seen: [] };
  try {
    const v = vault && JSON.parse(localStorage.getItem(storageKey(vault)) ?? "null");
    if (!v || !Array.isArray(v.entries) || !Array.isArray(v.seen)) return none;
    const entries = (v.entries as T[]).filter((e) => e && typeof e.key === "string");
    return { vault, entries, at: Math.max(-1, Math.min(Number(v.at) || 0, entries.length - 1)), seen: v.seen };
  } catch {
    return none;
  }
}

export function saveHistory<T extends Visit>(h: NavHistory<T>) {
  if (!h.vault) return;
  try {
    localStorage.setItem(storageKey(h.vault), JSON.stringify({ entries: h.entries, at: h.at, seen: h.seen }));
  } catch {}
}

/** `entry` is shown. Unless it is where we already are, it follows the current one and drops what was ahead. */
export function visit<T extends Visit>(h: NavHistory<T>, entry: T, session?: string): NavHistory<T> {
  let { entries, at, seen } = h;
  if (entries[at]?.key !== entry.key) {
    entries = [...entries.slice(0, at + 1), entry].slice(-KEEP);
    at = entries.length - 1;
  } else if (JSON.stringify(entries[at]) !== JSON.stringify(entry)) {
    entries = entries.map((e, i) => (i === at ? entry : e));
  }
  if (session && seen[0] !== session) seen = [session, ...seen.filter((s) => s !== session)].slice(0, KEEP);
  return entries === h.entries && seen === h.seen ? h : { ...h, entries, at, seen };
}

/**
 * The entry one step back (-1) or forward (1) from what is shown, passing over those that cannot be opened.
 * With nothing shown, back returns to the last one. -1 when there is nowhere to go.
 */
export function stepFrom<T extends Visit>(h: NavHistory<T>, d: -1 | 1, shown: string | null, usable: (e: T) => boolean): number {
  const here = h.entries[h.at]?.key === shown;
  for (let i = here || d > 0 ? h.at + d : h.at; i >= 0 && i < h.entries.length; i += d) {
    if (h.entries[i].key !== shown && usable(h.entries[i])) return i;
  }
  return -1;
}
