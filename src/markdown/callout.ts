// GitHub-style alerts: `> [!NOTE]` (also TIP, IMPORTANT, WARNING, CAUTION) turns a blockquote into a callout.
// The marker is removed from the text and the blockquote gets `callout callout-<kind>`; the title comes from CSS.

const KINDS = new Set(["note", "tip", "important", "warning", "caution"]);
const MARKER = /^\s*\[!(\w+)\][ \t]*\n?/;

export function remarkCallouts() {
  const walk = (node: any) => {
    if (node.type === "blockquote") {
      const text = node.children?.[0]?.type === "paragraph" ? node.children[0].children?.[0] : null;
      const m = text?.type === "text" ? MARKER.exec(text.value) : null;
      if (m && KINDS.has(m[1].toLowerCase())) {
        const kind = m[1].toLowerCase();
        text.value = text.value.slice(m[0].length);
        if (!text.value) node.children[0].children.shift();
        if (!node.children[0].children.length) node.children.shift();
        node.data = { ...node.data, hProperties: { className: ["callout", `callout-${kind}`] } };
      }
    }
    node.children?.forEach(walk);
  };
  return (tree: any) => walk(tree);
}
