import { useEffect, useMemo, useState } from "react";
import { AlertTriangle, Plus, X } from "lucide-react";
import { api, type EnvironmentForm as Parsed } from "./api";
import { applyForm, check, MAX_PORTS, portVar, type Form } from "./envForm";

const SAMPLE_ID = "a1b2c3d4";
const expand = (v: string) => v.split("{id}").join(SAMPLE_ID);

type Props = { text: string; onChange: (next: string) => void };

/** Form editor for an environment note's ports, variables and resources. It edits the note's frontmatter; the text stays the source. */
export function EnvironmentForm({ text, onChange }: Props) {
  const [parsed, setParsed] = useState<Parsed | null>(null);
  // The form's own copy while it is being edited, so a half-typed name is not rewritten by the parser underneath it.
  const [draft, setDraft] = useState<Form | null>(null);
  const [portInput, setPortInput] = useState("");

  useEffect(() => {
    const t = setTimeout(() => api.environmentForm(text).then(setParsed, () => setParsed(null)), 150);
    return () => clearTimeout(t);
  }, [text]);
  // A change made in the text replaces the draft; one made here has already been written to the text.
  useEffect(() => { setDraft(null); }, [parsed]);

  const form: Form | null = draft ?? (parsed && !parsed.parse_error ? parsed : null);
  const problems = useMemo(() => (form ? check(form) : []), [form]);

  if (!parsed) return <aside className="env-form"><p className="muted small">Reading…</p></aside>;
  if (parsed.parse_error || !form) {
    return (
      <aside className="env-form">
        <div className="env-problem error"><AlertTriangle size={13} /> The frontmatter is not valid YAML, so the form is off until it is fixed in the text:<pre>{parsed.parse_error}</pre></div>
      </aside>
    );
  }
  const set = (next: Form) => { setDraft(next); onChange(applyForm(text, next)); };
  const setVars = (vars: [string, string][]) => set({ ...form, vars });
  const setRes = (i: number, patch: Partial<Form["resources"][number]>) =>
    set({ ...form, resources: form.resources.map((r, j) => (j === i ? { ...r, ...patch } : r)) });
  const addPort = () => {
    const p = portInput.trim();
    if (p) set({ ...form, ports: [...form.ports, p] });
    setPortInput("");
  };

  return (
    <aside className="env-form">
      <section>
        <h4>Ports</h4>
        <p className="muted small">Each session reserves {MAX_PORTS} ports. Name them here; the agent gets them as variables.</p>
        <div className="env-chips">
          {form.ports.map((p, i) => (
            <span key={i} className="env-chip" title={`Set as ${portVar(p)}`}>
              <code>{portVar(p)}</code>
              <button className="icon" onClick={() => set({ ...form, ports: form.ports.filter((_, j) => j !== i) })} title="Remove"><X size={11} /></button>
            </span>
          ))}
          <input value={portInput} placeholder="web" spellCheck={false} size={8}
            onChange={(e) => setPortInput(e.target.value)}
            onKeyDown={(e) => { if (e.nativeEvent.isComposing) return; if (e.key === "Enter") addPort(); }}
            onBlur={addPort} />
        </div>
      </section>

      <section>
        <h4>Variables</h4>
        <p className="muted small">Set in the agent's environment. <code>{"{id}"}</code> is the session's short id.</p>
        {form.vars.map(([k, v], i) => (
          <div key={i} className="env-row">
            <input className="mono" value={k} placeholder="NAME" spellCheck={false}
              onChange={(e) => setVars(form.vars.map((p, j) => (j === i ? [e.target.value, p[1]] : p)))} />
            <input className="mono" value={v} placeholder="value" spellCheck={false}
              onChange={(e) => setVars(form.vars.map((p, j) => (j === i ? [p[0], e.target.value] : p)))} />
            <button className="icon" title="Remove" onClick={() => setVars(form.vars.filter((_, j) => j !== i))}><X size={12} /></button>
          </div>
        ))}
        <button className="small-btn" onClick={() => setVars([...form.vars, ["", ""]])}><Plus size={11} /> Variable</button>
      </section>

      <section>
        <h4>Resources</h4>
        <p className="muted small">Made for each session before the agent starts and removed after it, such as a database. Both commands must contain <code>{"{id}"}</code> and be safe to run twice.</p>
        {form.resources.map((r, i) => (
          <div key={i} className="env-resource">
            <div className="env-row">
              <input className="mono" value={r.name} placeholder="db" spellCheck={false} onChange={(e) => setRes(i, { name: e.target.value })} />
              <button className="icon" title="Remove the resource" onClick={() => set({ ...form, resources: form.resources.filter((_, j) => j !== i) })}><X size={12} /></button>
            </div>
            <label>create<input className="mono" value={r.create} placeholder="createdb app_{id}" spellCheck={false} onChange={(e) => setRes(i, { create: e.target.value })} /></label>
            <label>drop<input className="mono" value={r.drop} placeholder="dropdb --if-exists app_{id}" spellCheck={false} onChange={(e) => setRes(i, { drop: e.target.value })} /></label>
            {r.env.map(([k, v], j) => (
              <div key={j} className="env-row">
                <input className="mono" value={k} placeholder="DATABASE_URL" spellCheck={false}
                  onChange={(e) => setRes(i, { env: r.env.map((p, n) => (n === j ? [e.target.value, p[1]] : p)) })} />
                <input className="mono" value={v} placeholder="postgres://localhost/app_{id}" spellCheck={false}
                  onChange={(e) => setRes(i, { env: r.env.map((p, n) => (n === j ? [p[0], e.target.value] : p)) })} />
                <button className="icon" title="Remove" onClick={() => setRes(i, { env: r.env.filter((_, n) => n !== j) })}><X size={12} /></button>
              </div>
            ))}
            <button className="small-btn" onClick={() => setRes(i, { env: [...r.env, ["", ""]] })}><Plus size={11} /> Variable it sets</button>
          </div>
        ))}
        <button className="small-btn" onClick={() => set({ ...form, resources: [...form.resources, { name: "", create: "", drop: "", env: [] }] })}><Plus size={11} /> Resource</button>
      </section>

      {problems.length > 0 && (
        <section>
          {problems.map((p, i) => <div key={i} className={`env-problem ${p.level}`}><AlertTriangle size={13} /> {p.text}</div>)}
        </section>
      )}
      {parsed.invalid.length > 0 && problems.length === 0 && (
        <section>{parsed.invalid.map((t) => <div key={t} className="env-problem error"><AlertTriangle size={13} /> Left out: {t}</div>)}</section>
      )}

      {problems.every((p) => p.level !== "error") && (form.ports.length > 0 || form.vars.length > 0 || form.resources.length > 0) && (
        <section>
          <h4>A session gets</h4>
          <pre className="env-preview">{[
            ...form.ports.map((p, i) => `${portVar(p)}=${4000 + i}  (a reserved port)`),
            ...form.vars.map(([k, v]) => `${k}=${expand(v)}`),
            ...form.resources.flatMap((r) => r.env.map(([k, v]) => `${k}=${expand(v)}  (from ${r.name})`)),
          ].join("\n")}</pre>
          <p className="muted small">With a session id of <code>{SAMPLE_ID}</code>.</p>
        </section>
      )}
    </aside>
  );
}
