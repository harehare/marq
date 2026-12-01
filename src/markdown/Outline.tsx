import { useEffect, useState, type RefObject } from "react";

type Head = { el: HTMLElement; level: number; text: string };

/**
 * The headings of the rendered note as a side outline that follows the scroll position. It shows only when the
 * pane is wide enough to leave room beside the note (see `.outline` in App.css) and the note has several sections.
 */
export function Outline({ container, text }: { container: RefObject<HTMLElement | null>; text: string }) {
  const [heads, setHeads] = useState<Head[]>([]);
  const [current, setCurrent] = useState(0);

  useEffect(() => {
    const root = container.current;
    if (!root) return;
    const read = () => {
      const els = [...root.querySelectorAll<HTMLElement>(".preview .heading > :is(h1, h2, h3)")];
      setHeads(els.map((el) => ({ el, level: Number(el.tagName[1]), text: el.textContent ?? "" })));
    };
    // The preview renders from a deferred copy of the text, so read again once it has settled.
    const t = setTimeout(read, 150);
    return () => clearTimeout(t);
  }, [container, text]);

  useEffect(() => {
    const root = container.current;
    if (!root || heads.length < 3) return;
    const onScroll = () => {
      const top = root.getBoundingClientRect().top + 80;
      let at = 0;
      heads.forEach((h, i) => { if (h.el.getBoundingClientRect().top <= top) at = i; });
      setCurrent(at);
    };
    onScroll();
    root.addEventListener("scroll", onScroll, { passive: true });
    return () => root.removeEventListener("scroll", onScroll);
  }, [container, heads]);

  if (heads.length < 3) return null;
  const base = Math.min(...heads.map((h) => h.level));
  return (
    <nav className="outline" aria-label="Outline">
      <div className="outline-inner">
        {heads.map((h, i) => (
          <a key={i} className={i === current ? "on" : ""} style={{ paddingLeft: 8 + (h.level - base) * 12 }} title={h.text}
            onClick={() => h.el.scrollIntoView({ block: "start", behavior: "smooth" })}>{h.text}</a>
        ))}
      </div>
    </nav>
  );
}
