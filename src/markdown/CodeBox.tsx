import { useEffect, useState, type ReactNode } from "react";
import { Check, Copy } from "lucide-react";
import { classHighlighter, highlightCode } from "@lezer/highlight";
import { LanguageDescription } from "@codemirror/language";
import { languages } from "@codemirror/language-data";

/** Copies `text` and marks `el` as copied for a moment. */
export function copyFrom(el: HTMLElement, text: string) {
  navigator.clipboard.writeText(text).then(() => {
    el.classList.add("copied");
    setTimeout(() => el.classList.remove("copied"), 1000);
  }, () => {});
}

type Span = { text: string; cls: string };

// Highlighting a long block is not worth the wait or the markup.
const MAX_HIGHLIGHT = 20_000;

/** Highlighted spans for `code`, or null when the language is unknown. Loading the grammar is lazy. */
async function highlight(code: string, lang: string): Promise<Span[] | null> {
  const desc = LanguageDescription.matchLanguageName(languages, lang, true);
  if (!desc) return null;
  const support = await desc.load();
  const tree = support.language.parser.parse(code);
  const spans: Span[] = [];
  highlightCode(
    code, tree, classHighlighter,
    (text, cls) => spans.push({ text, cls }),
    () => spans.push({ text: "\n", cls: "" }),
  );
  return spans;
}

/** A diff: added and removed lines are coloured whole. */
function DiffLines({ code }: { code: string }) {
  return <>{code.split("\n").map((l, i, all) => {
    const cls = l.startsWith("+") && !l.startsWith("+++") ? "diff-add"
      : l.startsWith("-") && !l.startsWith("---") ? "diff-del"
      : l.startsWith("@@") ? "diff-hunk" : "";
    return <span key={i} className={cls}>{l}{i < all.length - 1 ? "\n" : ""}</span>;
  })}</>;
}

function Highlighted({ code, lang }: { code: string; lang: string }) {
  const [spans, setSpans] = useState<Span[] | null>(null);
  useEffect(() => {
    let live = true;
    setSpans(null);
    if (lang && code.length <= MAX_HIGHLIGHT) highlight(code, lang).then((s) => live && setSpans(s), () => {});
    return () => { live = false; };
  }, [code, lang]);
  if (!spans) return <>{code}</>;
  return <>{spans.map((s, i) => (s.cls ? <span key={i} className={s.cls}>{s.text}</span> : s.text))}</>;
}

/** A fenced code block: language label, copy button, and syntax colours (red/green lines for `diff`). */
export function CodeBox({ code, lang, children }: { code: string; lang?: string; children?: ReactNode }) {
  const text = code.replace(/\n$/, "");
  return (
    <div className="codeblock">
      {lang && <span className="codeblock-lang">{lang}</span>}
      <button className="icon md-copy" title="Copy" onClick={(e) => copyFrom(e.currentTarget, text)}>
        <Copy size={12} /><Check size={12} />
      </button>
      <pre><code>{children ?? (lang === "diff" || lang === "patch" ? <DiffLines code={text} /> : <Highlighted code={text} lang={lang ?? ""} />)}</code></pre>
    </div>
  );
}
