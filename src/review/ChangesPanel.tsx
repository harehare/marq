import { memo, useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { attempt } from "../attempt";
import { listen } from "@tauri-apps/api/event";
import { openUrl } from "@tauri-apps/plugin-opener";
import { ask } from "@tauri-apps/plugin-dialog";
import {
  GitBranch, GitCommitHorizontal, GitPullRequest, RefreshCw, FolderOpen, Terminal as TerminalIcon, Code2, Trash2,
  ChevronRight, AlertCircle, CheckCircle2, Pencil, ArrowUp, Check, Loader2, MessageSquareText, Send, TextCursorInput,
  Search, ChevronUp, ChevronDown, X, Copy, ListTree, List, Folder,
} from "lucide-react";
import { api, Changes, Worktree } from "../api";
import { countMatches, DiffComment, DiffView } from "./DiffView";
import { useIgnoreWhitespace } from "./diffPrefs";
import { Resizer, usePaneSize } from "../Resizer";
import { composing, FIND_EVENT } from "../keys";

type Props = {
  vault: string; sessionId: string; worktree: Worktree; title: string; running: boolean;
  /** One of the session's other directories' repositories, instead of its own worktree. */
  repo?: string;
  /** The project's own checkout rather than a worktree: uncommitted changes only, nothing to rename, commit or remove. */
  checkout?: boolean;
  /** Puts text into the session's message box. */
  onCompose: (text: string) => void;
  /** Sends text to the session right away. */
  onSend: (text: string) => Promise<void>;
};

const MAX_DIFF_LINES = 600;

/** A file's diff as a fenced block for a message. */
function diffBlock(file: string, diff: string) {
  const body = diff.split("\n").filter((l) => !/^(diff --git|index |--- |\+\+\+ )/.test(l));
  const cut = body.length > MAX_DIFF_LINES;
  return `\`${file}\`\n\`\`\`diff\n${body.slice(0, MAX_DIFF_LINES).join("\n").trimEnd()}\n\`\`\`${cut ? `\n(${body.length - MAX_DIFF_LINES} more lines cut)` : ""}`;
}

/** Review comments as one message: where, the code, and what to do. */
function reviewMessage(comments: DiffComment[], where?: string) {
  const parts = comments.map((c) => `**${c.file} ${c.label}**\n\`\`\`diff\n${c.code.join("\n")}\n\`\`\`\n${c.text}`);
  const dir = where ? ` in ${where}` : "";
  return `Review comments on your changes${dir}. Address each one:\n\n${parts.join("\n\n")}`;
}

const reviewKey = (sessionId: string, repo?: string) => `marq.review.${sessionId}${repo ? `:${repo}` : ""}`;

const viewedKey = (sessionId: string, repo?: string) => `marq.viewed.${sessionId}${repo ? `:${repo}` : ""}`;

/** The files marked as viewed: path to the content hash seen. */
function storedViewed(key: string): Record<string, string> {
  try {
    return JSON.parse(localStorage.getItem(key) ?? "{}");
  } catch {
    return {};
  }
}

type Action = "commit" | "push" | "pr" | "remove" | "rename";

const STATUS_LABEL: Record<string, string> = { A: "added", M: "modified", D: "deleted", R: "renamed", "?": "new" };

type FileChange = Changes["files"][number];
type TreeNode = { name: string; path: string; dirs: Map<string, TreeNode>; files: FileChange[] };

/** The changed files as folders. */
function buildTree(files: FileChange[]): TreeNode {
  const root: TreeNode = { name: "", path: "", dirs: new Map(), files: [] };
  for (const f of files) {
    const parts = f.path.split("/");
    let at = root;
    for (const part of parts.slice(0, -1)) {
      const path = at.path ? `${at.path}/${part}` : part;
      if (!at.dirs.has(part)) at.dirs.set(part, { name: part, path, dirs: new Map(), files: [] });
      at = at.dirs.get(part)!;
    }
    at.files.push(f);
  }
  return root;
}

const filesUnder = (n: TreeNode): FileChange[] => [...n.files, ...[...n.dirs.values()].flatMap(filesUnder)];

const TREE_KEY = "marq.changes.tree";

function storedComments(key: string): DiffComment[] {
  try {
    return JSON.parse(localStorage.getItem(key) ?? "[]");
  } catch {
    return [];
  }
}

function ChangesPanelView({ vault, sessionId, worktree: initial, title, running, repo, checkout = false, onCompose, onSend }: Props) {
  // Review comments, kept until sent.
  const [comments, setComments] = useState<DiffComment[]>(() => storedComments(reviewKey(sessionId, repo)));
  useEffect(() => {
    try {
      if (comments.length) localStorage.setItem(reviewKey(sessionId, repo), JSON.stringify(comments));
      else localStorage.removeItem(reviewKey(sessionId, repo));
    } catch {}
  }, [comments, sessionId]);
  const [sendingReview, setSendingReview] = useState(false);
  const [viewed, setViewed] = useState(() => storedViewed(viewedKey(sessionId, repo)));
  // Local copy, since renaming the branch changes it without reloading the session.
  const [worktree, setWorktree] = useState(initial);
  const [editingBranch, setEditingBranch] = useState<string | null>(null);
  const [branchCopied, setBranchCopied] = useState(false);
  const [changes, setChanges] = useState<Changes | null>(null);
  const [open, setOpen] = useState<Record<string, string | null>>({});
  // The files as a list of paths, or as folders that open and close.
  const [tree, setTree] = useState(() => {
    try {
      return localStorage.getItem(TREE_KEY) === "true";
    } catch {
      return false;
    }
  });
  const [closedDirs, setClosedDirs] = useState<Set<string>>(new Set());
  const [message, setMessage] = useState(title);
  const [notice, setNotice] = useState<{ ok: boolean; text: string; url?: string } | null>(null);
  // Successes fade on their own; errors and links stay until clicked.
  useEffect(() => {
    if (!notice?.ok || notice.url) return;
    const t = setTimeout(() => setNotice(null), 4000);
    return () => clearTimeout(t);
  }, [notice]);
  // What is running now, e.g. "push", so its button and the status line can show it.
  const [pending, setPending] = useState<{ kind: Action; label: string } | null>(null);
  const busy = pending !== null;
  const commitHeight = usePaneSize("commitMessage", 60, 34, 360);
  // Search in the diffs: null when closed. Every file's diff is loaded for it, not only expanded ones.
  const [search, setSearch] = useState<string | null>(null);
  const [diffs, setDiffs] = useState<Record<string, string>>({});
  const [hit, setHit] = useState(0);
  // Set from the bar above each diff; lines that differ only in whitespace then show as unchanged.
  const [ignoreWs] = useIgnoreWhitespace();
  const searchRef = useRef<HTMLInputElement>(null);

  // Read through a ref so `refresh` stays stable; otherwise expanding a diff re-subscribes
  // the event listeners below, and an event arriving in that gap is lost.
  const openRef = useRef(open);
  const ignoreWsRef = useRef(ignoreWs);
  useLayoutEffect(() => {
    openRef.current = open;
    ignoreWsRef.current = ignoreWs;
  });
  // Refreshes can overlap (one per tool result); only the latest may apply its result.
  const generation = useRef(0);

  const refresh = useCallback(async () => {
    const mine = ++generation.current;
    try {
      const c = await api.sessionChanges(vault, sessionId, repo);
      // Reload diffs that are expanded, since the files may have changed.
      const expanded = Object.keys(openRef.current).filter((f) => openRef.current[f] !== null);
      const entries = (
        await Promise.all(expanded.map(async (f) => [f, await api.sessionFileDiff(vault, sessionId, f, repo, ignoreWsRef.current).catch(() => null)] as const))
      ).filter((e): e is readonly [string, string] => e[1] !== null);
      if (mine !== generation.current) return;
      setChanges(c);
      // The agent may rename the branch with git; show what is checked out.
      if (c.branch) setWorktree((w) => (w.branch === c.branch ? w : { ...w, branch: c.branch! }));
      // Skip files collapsed in the meantime.
      if (entries.length) setOpen((o) => ({ ...o, ...Object.fromEntries(entries.filter(([f]) => o[f] !== null)) }));
    } catch (e) {
      if (mine === generation.current) setNotice({ ok: false, text: String(e) });
    }
  }, [vault, sessionId, repo]);

  useEffect(() => {
    refresh();
  }, [vault, sessionId, repo, ignoreWs]); // eslint-disable-line react-hooks/exhaustive-deps

  // Refresh after each file-editing tool result and when the turn ends.
  useEffect(() => {
    const un1 = listen<{ session_id: string; event: any }>("session://event", (e) => {
      if (e.payload.session_id === sessionId && (e.payload.event.type === "tool_result" || e.payload.event.type === "turn_end")) refresh();
    });
    const un2 = listen<{ session_id: string }>("session://exit", (e) => e.payload.session_id === sessionId && refresh());
    return () => {
      un1.then((f) => f());
      un2.then((f) => f());
    };
  }, [sessionId, refresh]);

  const toggle = async (file: string) => {
    if (open[file] !== undefined && open[file] !== null) {
      setOpen((o) => ({ ...o, [file]: null }));
      return;
    }
    const diff = await api.sessionFileDiff(vault, sessionId, file, repo, ignoreWs);
    setOpen((o) => ({ ...o, [file]: diff }));
  };

  const setFileViewed = (f: FileChange, on: boolean) => {
    const next = { ...viewed };
    if (on) {
      next[f.path] = f.hash;
      setOpen((o) => ({ ...o, [f.path]: null }));
    } else delete next[f.path];
    setViewed(next);
    try {
      localStorage.setItem(viewedKey(sessionId, repo), JSON.stringify(next));
    } catch {}
  };

  const act = async (kind: Action, label: string, fn: () => Promise<{ text: string; url?: string }>) => {
    setPending({ kind, label });
    setNotice(null);
    await attempt(async () => {
      setNotice({ ok: true, ...(await fn()) });
      await refresh();
    }, (e) => {
      setNotice({ ok: false, text: String(e) });
    }, () => setPending(null));
  };

  const commit = () =>
    act("commit", "Committing…", async () => ({ text: `Committed ${await api.sessionCommit(vault, sessionId, message || title, repo)}` }));
  const push = () =>
    act("push", `Pushing ${worktree.branch} to the remote…`, async () => ({ text: `Pushed to ${await api.sessionPush(vault, sessionId, repo)}` }));
  const pr = () =>
    act("pr", `Pushing ${worktree.branch} and creating a pull request…`, async () => {
      const url = await api.sessionCreatePr(vault, sessionId, message || title, repo);
      return { text: "Pull request created", url };
    });
  /** The button's icon, or a spinner while its action runs. */
  const icon = (kind: Action, Icon: typeof ArrowUp) =>
    pending?.kind === kind ? <Loader2 size={14} className="spin" /> : <Icon size={14} />;
  const remove = async () => {
    const ok = await ask(`Remove the worktree at ${worktree.path}?\n\nThe branch ${worktree.branch} is kept.`, {
      title: "Remove worktree", kind: "warning", okLabel: "Remove",
    });
    if (!ok) return;
    act("remove", "Removing the worktree…", async () => {
      await api.sessionRemoveWorktree(vault, sessionId, repo);
      return { text: "Worktree removed. The branch is kept." };
    });
  };

  // Load the diffs to search when the search opens and whenever the changes do.
  useEffect(() => {
    if (search === null || !changes) return;
    let stale = false;
    Promise.all(changes.files.map(async (f) => [f.path, await api.sessionFileDiff(vault, sessionId, f.path, repo, ignoreWs).catch(() => "")] as const))
      .then((entries) => !stale && setDiffs(Object.fromEntries(entries)));
    return () => {
      stale = true;
    };
  }, [search === null, changes, vault, sessionId, ignoreWs]); // eslint-disable-line react-hooks/exhaustive-deps

  const query = search?.trim() ?? "";
  // Files with matches, in list order, and where each one's matches start in the overall count.
  const found = (() => {
    if (!query || !changes) return null;
    let total = 0;
    const files = changes.files.flatMap((f) => {
      const n = countMatches(diffs[f.path] ?? "", query);
      if (!n) return [];
      const start = total;
      total += n;
      return [{ path: f.path, start, n }];
    });
    return { files, total };
  })();
  const current = found?.total ? ((hit % found.total) + found.total) % found.total : -1;
  const step = (d: number) => setHit((h) => h + d);
  const openSearch = () => {
    setSearch((s) => s ?? "");
    requestAnimationFrame(() => searchRef.current?.select());
  };

  const uncommitted = changes?.dirty ?? false;
  /** Expanded, even when its diff is empty (an empty file, say). */
  const isOpen = (file: string) => open[file] !== undefined && open[file] !== null;

  const composeDiff = async (files: string[]) => {
    const blocks = await Promise.all(files.map(async (f) => diffBlock(f, open[f] ?? (await api.sessionFileDiff(vault, sessionId, f, repo, ignoreWs)))));
    onCompose(`${files.length > 1 ? "These changes" : "This change"} (${checkout ? "uncommitted" : `against ${worktree.base_branch}`}):\n\n${blocks.join("\n\n")}\n\n`);
  };

  const sendReview = async () => {
    setSendingReview(true);
    await attempt(async () => {
      await onSend(reviewMessage(comments, repo ? worktree.path : undefined));
      setComments([]);
      setNotice({ ok: true, text: `Sent ${comments.length} comment${comments.length === 1 ? "" : "s"} to the session` });
    }, (e) => {
      setNotice({ ok: false, text: String(e) });
    }, () => setSendingReview(false));
  };

  // ⌘F on the session's tab.
  useEffect(() => {
    const on = (e: Event) => (e as CustomEvent<string>).detail === `session:${sessionId}` && openSearch();
    window.addEventListener(FIND_EVENT, on);
    return () => window.removeEventListener(FIND_EVENT, on);
  });

  /** One changed file: its row, and its diff when open. In the tree it shows only its name, indented under its folder. */
  const fileEl = (f: FileChange, depth: number) => (
    <div key={f.path} className={`file ${isOpen(f.path) ? "open" : ""} ${viewed[f.path] === f.hash ? "viewed" : ""}`}>
      <div className="file-row">
        <button className="file-head" style={tree ? { paddingLeft: 8 + depth * 12 } : undefined} onClick={() => toggle(f.path)} title={f.path}>
          <ChevronRight size={12} className="chev" />
          <span className={`fstatus s-${f.status === "?" ? "new" : f.status}`} title={STATUS_LABEL[f.status]}>{f.status === "?" ? "A" : f.status}</span>
          <span className="fpath ellipsis">{tree ? f.path.split("/").pop() : f.path}</span>
          {comments.some((c) => c.file === f.path) && (
            <span className="file-comments"><MessageSquareText size={11} /> {comments.filter((c) => c.file === f.path).length}</span>
          )}
          {viewed[f.path] !== undefined && viewed[f.path] !== f.hash && <span className="file-stale">changed</span>}
          <span className="diffstat small"><span className="add">+{f.additions}</span> <span className="del">−{f.deletions}</span></span>
        </button>
        <button className="icon file-compose" title="Put this file's diff into the message box" onClick={() => composeDiff([f.path])}>
          <TextCursorInput size={12} />
        </button>
        <input type="checkbox" className="file-viewed" title="Viewed" aria-label={`Viewed ${f.path}`}
          checked={viewed[f.path] === f.hash} onChange={(e) => setFileViewed(f, e.target.checked)} />
      </div>
      {isOpen(f.path) && (
        <DiffView file={f.path} diff={open[f.path]!} comments={comments.filter((c) => c.file === f.path)}
          onComment={(c) => setComments((cs) => [...cs, { ...c, id: crypto.randomUUID() }])}
          onRemoveComment={(id) => setComments((cs) => cs.filter((c) => c.id !== id))} />
      )}
    </div>
  );

  /** A folder's folders (a chain of single folders shown as one, `src/review`) and then its files. */
  const renderNode = (n: TreeNode, depth: number): React.ReactNode => (
    <>
      {[...n.dirs.values()].sort((a, b) => a.name.localeCompare(b.name)).map((d) => {
        let node = d;
        let name = d.name;
        while (node.files.length === 0 && node.dirs.size === 1) {
          node = [...node.dirs.values()][0];
          name += `/${node.name}`;
        }
        const closed = closedDirs.has(node.path);
        const all = filesUnder(node);
        return (
          <div key={node.path} className={`tree-dir ${closed ? "" : "open"}`}>
            <button className="tree-dir-head" style={{ paddingLeft: 8 + depth * 12 }} title={node.path}
              onClick={() => setClosedDirs((c) => { const next = new Set(c); if (!next.delete(node.path)) next.add(node.path); return next; })}>
              <ChevronRight size={12} className="chev" />
              <Folder size={12} className="tree-dir-icon" />
              <span className="fpath ellipsis">{name}</span>
              <span className="muted small">{all.length}</span>
              <span className="diffstat small"><span className="add">+{all.reduce((a, f) => a + f.additions, 0)}</span> <span className="del">−{all.reduce((a, f) => a + f.deletions, 0)}</span></span>
            </button>
            {!closed && renderNode(node, depth + 1)}
          </div>
        );
      })}
      {[...n.files].sort((a, b) => a.path.localeCompare(b.path)).map((f) => fileEl(f, depth))}
    </>
  );

  return (
    <div className="changes">
      <div className="changes-head">
        <div className="branch">
          <GitBranch size={13} />
          {editingBranch === null ? (
            <button className="branch-name" title="Rename the branch" disabled={checkout} onClick={() => setEditingBranch(worktree.branch)}>
              <span className="ellipsis">{worktree.branch}</span> <Pencil size={11} />
            </button>
          ) : (
            <input
              className="branch-input"
              autoFocus
              value={editingBranch}
              onChange={(e) => setEditingBranch(e.target.value)}
              onBlur={() => setEditingBranch(null)}
              onKeyDown={(e) => {
                if (e.key === "Escape") setEditingBranch(null);
                if (e.key === "Enter" && !composing(e)) {
                  const name = editingBranch.trim();
                  setEditingBranch(null);
                  if (!name || name === worktree.branch) return;
                  act("rename", `Renaming the branch to ${name}…`, async () => {
                    setWorktree(await api.sessionRenameBranch(vault, sessionId, name, repo));
                    return { text: `Renamed the branch to ${name}` };
                  });
                }
              }}
            />
          )}
          {editingBranch === null && (
            <button className="icon branch-copy" title={`Copy the branch name\n⌥-click to copy the worktree path`}
              onClick={(e) => {
                navigator.clipboard.writeText(e.altKey ? worktree.path : worktree.branch).then(() => {
                  setBranchCopied(true);
                  setTimeout(() => setBranchCopied(false), 1200);
                }, () => {});
              }}>
              {branchCopied ? <Check size={12} /> : <Copy size={12} />}
            </button>
          )}
          {checkout ? <span className="muted">uncommitted</span> : <span className="muted">← {worktree.base_branch}</span>}
        </div>
        {!!changes?.files.length && (
          <span className="muted small">{changes.files.filter((f) => viewed[f.path] === f.hash).length}/{changes.files.length} viewed</span>
        )}
        <div className="diffstat">
          <span className="add">+{changes?.additions ?? 0}</span> <span className="del">−{changes?.deletions ?? 0}</span>
        </div>
        <button className="icon" onClick={() => composeDiff(changes?.files.map((f) => f.path) ?? [])} disabled={!changes?.files.length}
          title="Put the whole diff into the message box"><TextCursorInput size={13} /></button>
        <button className="icon" onClick={openSearch} disabled={!changes?.files.length} title="Search the diffs (⌘F)"><Search size={13} /></button>
        <button className={`icon ${tree ? "on" : ""}`} onClick={() => setTree((t) => { try { localStorage.setItem(TREE_KEY, String(!t)); } catch {} return !t; })}
          title={tree ? "Show the files as a list" : "Show the files as folders"}>{tree ? <List size={13} /> : <ListTree size={13} />}</button>
        <button className="icon" onClick={refresh} title="Refresh"><RefreshCw size={13} /></button>
      </div>
      {search !== null && (
        <div className="diff-search">
          <Search size={13} className="muted" />
          <input ref={searchRef} autoFocus value={search} placeholder="Search the diffs" spellCheck={false}
            onChange={(e) => { setSearch(e.target.value); setHit(0); }}
            onKeyDown={(e) => {
              if (composing(e)) return;
              if (e.key === "Enter") step(e.shiftKey ? -1 : 1);
              if (e.key === "Escape") setSearch(null);
            }} />
          <span className="muted small">{found ? (found.total ? `${current + 1}/${found.total}` : "No matches") : ""}</span>
          <button className="icon" onClick={() => step(-1)} disabled={!found?.total} title="Previous (⇧↵)"><ChevronUp size={13} /></button>
          <button className="icon" onClick={() => step(1)} disabled={!found?.total} title="Next (↵)"><ChevronDown size={13} /></button>
          <button className="icon" onClick={() => setSearch(null)} title="Close (Esc)"><X size={13} /></button>
        </div>
      )}
      <div className="open-in">
        <button className="icon" onClick={() => api.openIn(worktree.path, "finder")} title="Reveal in Finder"><FolderOpen size={14} /></button>
        <button className="icon" title="Terminal in the worktree"
          onClick={() => window.dispatchEvent(new CustomEvent("marq:terminal", { detail: { cwd: worktree.path, title: worktree.branch } }))}>
          <TerminalIcon size={14} />
        </button>
        <button className="icon" onClick={() => api.openIn(worktree.path, "vscode")} title="Open in VS Code"><Code2 size={14} /></button>
        <span className="spacer" />
        {!checkout && <button className="icon danger" onClick={remove} disabled={running || busy} title="Remove worktree"><Trash2 size={14} /></button>}
      </div>

      {notice && (
        <div className={`banner ${notice.ok ? "ok" : "error"}`} onClick={() => setNotice(null)}>
          {notice.ok ? <CheckCircle2 size={14} /> : <AlertCircle size={14} />}
          <span>{notice.text}</span>
          {notice.url && <a onClick={(e) => { e.stopPropagation(); openUrl(notice.url!); }}>{notice.url}</a>}
        </div>
      )}

      <div className="files">
        {changes?.files.length === 0 && <div className="muted small pad">{checkout ? "No uncommitted changes." : "No changes in the worktree yet."}</div>}
        {/* While searching, only files with matches are listed, expanded. */}
        {found && found.files.map((m) => (
          <div key={m.path} className="file open">
            <div className="file-row">
              <button className="file-head" onClick={() => setHit(m.start)}>
                <ChevronRight size={12} className="chev" />
                <span className="fpath ellipsis">{m.path}</span>
                <span className="muted small">{m.n}</span>
              </button>
            </div>
            <DiffView file={m.path} diff={diffs[m.path]} highlight={query}
              current={current >= m.start && current < m.start + m.n ? current - m.start : -1}
              comments={comments.filter((c) => c.file === m.path)}
              onComment={(c) => setComments((cs) => [...cs, { ...c, id: crypto.randomUUID() }])}
              onRemoveComment={(id) => setComments((cs) => cs.filter((c) => c.id !== id))} />
          </div>
        ))}
        {!found && changes && (tree ? renderNode(buildTree(changes.files), 0) : changes.files.map((f) => fileEl(f, 0)))}
      </div>

      {comments.length > 0 && (
        <div className="review-bar">
          <MessageSquareText size={13} />
          <span>{comments.length} comment{comments.length === 1 ? "" : "s"}</span>
          <span className="spacer" />
          <button className="icon" title="Discard all comments" onClick={() => setComments([])}><Trash2 size={13} /></button>
          <button onClick={() => { onCompose(reviewMessage(comments, repo ? worktree.path : undefined) + "\n\n"); setComments([]); }} title="Put them into the message box to add instructions">
            <TextCursorInput size={13} /> Edit first
          </button>
          <button className="primary" onClick={sendReview} disabled={sendingReview}
            title={running ? "Queued for after this turn" : "Send to this session"}>
            {sendingReview ? <Loader2 size={13} className="spin" /> : <Send size={13} />} Send review
          </button>
        </div>
      )}

      {(changes?.commits.length ?? 0) > 0 && (
        <div className="commits">
          <div className="section-title">Commits</div>
          {changes!.commits.map((c) => (
            <div key={c} className="commit"><GitCommitHorizontal size={12} /> <span className="mono">{c.slice(0, 7)}</span> {c.slice(8)}</div>
          ))}
        </div>
      )}

      {!checkout && <div className="review-actions">
        <Resizer axis="y" sign={-1} pane={commitHeight} />
        <textarea className="commit-message" value={message} onChange={(e) => setMessage(e.target.value)}
          placeholder="Commit message (first line is the subject)" style={{ height: commitHeight.size }} />
        {pending ? (
          <div className="push-status small working"><Loader2 size={12} className="spin" /> {pending.label}</div>
        ) : changes && (changes.commits.length > 0 || changes.upstream) && (
          <div className="push-status small">
            {changes.ahead > 0 ? (
              <span><ArrowUp size={12} /> {changes.ahead} commit{changes.ahead === 1 ? "" : "s"} to push
                {changes.upstream ? ` to ${changes.upstream}` : " (not pushed yet)"}</span>
            ) : (
              <span className="muted"><Check size={12} /> Up to date with {changes.upstream}</span>
            )}
          </div>
        )}
        <div className="row">
          <button onClick={commit} disabled={!uncommitted || running || busy}>
            {icon("commit", GitCommitHorizontal)} {pending?.kind === "commit" ? "Committing…" : "Commit"}
          </button>
          <button onClick={push} disabled={running || busy || !changes?.ahead}
            title={changes?.ahead ? `git push -u origin ${worktree.branch}` : "Nothing to push"}>
            {icon("push", ArrowUp)} {pending?.kind === "push" ? "Pushing…" : "Push"}
          </button>
          <button className="primary" onClick={pr} disabled={running || busy || uncommitted || !changes?.commits.length}
            title={uncommitted ? "Commit first, then create a pull request" : ""}>
            {icon("pr", GitPullRequest)} {pending?.kind === "pr" ? "Creating PR…" : "Create PR"}
          </button>
        </div>
      </div>}
    </div>
  );
}

/** Memoized: the session view renders on every keystroke in its composer. */
export const ChangesPanel = memo(ChangesPanelView);
