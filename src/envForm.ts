// Writing an environment note's `ports`, `vars` and `resources` back into its frontmatter, and checking them as
// the form is filled in. Every other line of the note is kept as written.

import type { EnvironmentForm } from "./api";

export type Form = Pick<EnvironmentForm, "ports" | "vars" | "resources">;

export const MAX_PORTS = 4;
/// Variables that change how a process starts or where it talks to: allowed in your own note, but worth a second look.
const RISKY = /^(PATH|NODE_OPTIONS|LD_PRELOAD|LD_LIBRARY_PATH|ANTHROPIC_\w+|DYLD_\w+|HOME|SHELL)$/;

export const varNameOk = (n: string) => /^[A-Za-z_][A-Za-z0-9_]*$/.test(n);
export const resourceNameOk = (n: string) => /^[A-Za-z0-9_-]+$/.test(n);
/** `web` is MARQ_PORT_WEB: the name Marq builds from what is typed. */
export const portVar = (p: string) => `MARQ_PORT_${p.toUpperCase().replace(/[^A-Z0-9_]/g, "")}`;

export type Problem = { level: "error" | "warn"; text: string };

export function check(f: Form): Problem[] {
  const out: Problem[] = [];
  const err = (text: string) => out.push({ level: "error", text });
  const warn = (text: string) => out.push({ level: "warn", text });
  const ports = f.ports.map(portVar);
  if (f.ports.length > MAX_PORTS) err(`At most ${MAX_PORTS} ports: a session reserves ${MAX_PORTS}, so the rest are ignored`);
  if (f.ports.some((p) => portVar(p) === "MARQ_PORT_")) err("A port name needs letters or digits");
  if (new Set(ports).size < ports.length) err("The same port is named twice");
  const keys = (kind: string, pairs: [string, string][]) => {
    const seen = new Set<string>();
    for (const [k] of pairs) {
      if (!varNameOk(k)) err(`${kind}: “${k || " "}” is not a valid variable name (letters, digits and _, not starting with a digit)`);
      else if (seen.has(k)) err(`${kind}: ${k} is set twice`);
      else if (RISKY.test(k)) warn(`${kind}: ${k} changes how the agent's process runs. Is that what you want?`);
      seen.add(k);
    }
  };
  keys("Variables", f.vars);
  const names = new Set<string>();
  for (const r of f.resources) {
    const at = `Resource ${r.name || "(unnamed)"}`;
    if (!resourceNameOk(r.name)) err(`${at}: the name may use letters, digits, - and _`);
    else if (names.has(r.name)) err(`${at}: the name is used twice`);
    names.add(r.name);
    if (!r.create.trim() || !r.drop.trim()) err(`${at}: it needs both create and drop, or it is left out`);
    else if (!r.create.includes("{id}") || !r.drop.includes("{id}")) {
      err(`${at}: create and drop must both contain {id}, or one session could create or drop what the others share`);
    }
    keys(`${at} env`, r.env);
  }
  return out;
}

const q = (s: string) => JSON.stringify(s);

function block(key: string, f: Form): string[] {
  if (key === "ports") return f.ports.length ? [`ports: [${f.ports.map((p) => (/^[A-Za-z0-9_]+$/.test(p) ? p : q(p))).join(", ")}]`] : [];
  if (key === "vars") return f.vars.length ? ["vars:", ...f.vars.map(([k, v]) => `  ${k}: ${q(v)}`)] : [];
  if (!f.resources.length) return [];
  const lines = ["resources:"];
  for (const r of f.resources) {
    lines.push(`  ${r.name}:`, `    create: ${q(r.create)}`, `    drop: ${q(r.drop)}`);
    if (r.env.length) lines.push("    env:", ...r.env.map(([k, v]) => `      ${k}: ${q(v)}`));
  }
  return lines;
}

/** The note with its `ports`, `vars` and `resources` replaced by the form's. A key that is emptied is removed. */
export function applyForm(text: string, f: Form): string {
  const m = /^---\n([\s\S]*?)\n---(\n|$)/.exec(text);
  if (!m) return text;
  let lines = m[1].split("\n");
  for (const key of ["ports", "vars", "resources"] as const) {
    const start = lines.findIndex((l) => l.startsWith(`${key}:`));
    const next = block(key, f);
    if (start < 0) {
      // Before the commented-out template lines that follow the last real key, which stay where they are.
      if (next.length) lines = [...lines, ...next];
      continue;
    }
    // The old block runs to the next line that starts a top-level key or a comment.
    let end = start + 1;
    while (end < lines.length && /^\s/.test(lines[end])) end++;
    lines = [...lines.slice(0, start), ...next, ...lines.slice(end)];
  }
  return `---\n${lines.join("\n")}\n---${m[2]}${text.slice(m[0].length)}`;
}

/** Whether the note is an environment note, from its frontmatter. */
export const isEnvironmentNote = (text: string | null) => !!text && /^---\n(?:[\s\S]*?\n)?type:\s*["']?environment["']?\s*(\n|$)/.test(text.split("\n---")[0] + "\n");
