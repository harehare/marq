import { useEffect, useRef, useState } from "react";
import { AlertCircle, ArrowRight, Check, FolderGit2, GitCommitHorizontal, Loader2, Upload } from "lucide-react";
import { api, PushPlan } from "../api";

/**
 * What Push sends, before it is sent, for a session without a worktree: the project's current branch and,
 * in a workspace, those of its other repositories, each with its target and the commits that go.
 * The ones with something to push are ticked; Push sends the ticked ones in turn.
 */
export function PushPopover({ vault, sessionId, onDone, onClose }: {
  vault: string; sessionId: string;
  /** After the push: what went, and what failed. */
  onDone: (pushed: string[], errors: string[]) => void;
  onClose: () => void;
}) {
  const [plans, setPlans] = useState<PushPlan[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [picked, setPicked] = useState<Set<string>>(new Set());
  const [pushing, setPushing] = useState<string | null>(null);
  const ref = useRef<HTMLDivElement>(null);

  useEffect(() => {
    api.sessionPushPlan(vault, sessionId).then((p) => {
      setPlans(p);
      setPicked(new Set(p.filter((x) => x.branch && x.ahead > 0).map((x) => x.repo)));
    }, (e) => setError(String(e)));
  }, [vault, sessionId]);

  // Closes on a click outside or Escape, unless a push is under way.
  useEffect(() => {
    if (pushing) return;
    const down = (e: MouseEvent) => !ref.current?.contains(e.target as Node) && onClose();
    const key = (e: KeyboardEvent) => e.key === "Escape" && (e.stopPropagation(), onClose());
    document.addEventListener("mousedown", down);
    document.addEventListener("keydown", key, true);
    return () => {
      document.removeEventListener("mousedown", down);
      document.removeEventListener("keydown", key, true);
    };
  }, [pushing, onClose]);

  const push = async () => {
    const pushed: string[] = [];
    const errors: string[] = [];
    for (const [i, p] of (plans ?? []).entries()) {
      if (!picked.has(p.repo)) continue;
      setPushing(p.repo);
      try {
        pushed.push(`${name(p.repo)} → ${await api.sessionPushCwd(vault, sessionId, i === 0 ? undefined : p.repo)}`);
      } catch (e) {
        errors.push(`${name(p.repo)}: ${e}`);
      }
    }
    setPushing(null);
    onDone(pushed, errors);
  };

  const toggle = (repo: string) => {
    const next = new Set(picked);
    if (next.has(repo)) next.delete(repo);
    else next.add(repo);
    setPicked(next);
  };
  const several = (plans?.length ?? 0) > 1;

  return (
    <div ref={ref} className="push-popover" role="dialog" aria-label="Push">
      <div className="push-popover-head">
        <Upload size={13} /> {several ? "Push the workspace's repositories" : "Push"}
      </div>
      {error ? (
        <div className="banner error"><AlertCircle size={14} /> {error}</div>
      ) : !plans ? (
        <div className="muted small pad"><Loader2 size={12} className="spin" /> Checking what would be pushed…</div>
      ) : (
        <div className="push-plans">
          {plans.map((p, i) => {
            const can = !!p.branch && p.ahead > 0;
            return (
              <label key={p.repo} className={`push-plan ${can ? "" : "idle"}`}>
                <input type="checkbox" checked={picked.has(p.repo)} disabled={!can || !!pushing} onChange={() => toggle(p.repo)} />
                <div className="push-plan-body">
                  <div className="push-plan-repo" title={p.repo}>
                    <FolderGit2 size={12} /> <b>{name(p.repo)}</b>
                    {several && <span className="muted small">{i === 0 ? "project" : "workspace directory"}</span>}
                    {pushing === p.repo && <Loader2 size={12} className="spin" />}
                  </div>
                  {p.branch ? (
                    <div className="push-plan-target mono small">
                      {p.branch} <ArrowRight size={11} /> {p.target}
                      {!p.tracked && <span className="push-new">new branch</span>}
                    </div>
                  ) : (
                    <div className="muted small">Detached HEAD: check out a branch to push.</div>
                  )}
                  {p.branch && (p.ahead > 0 ? (
                    <ul className="push-commits">
                      {p.commits.map((c) => (
                        <li key={c}><GitCommitHorizontal size={11} /> <span className="mono">{c.slice(0, 7)}</span> <span className="ellipsis">{c.slice(8)}</span></li>
                      ))}
                      {p.ahead > p.commits.length && <li className="muted">and {p.ahead - p.commits.length} more</li>}
                    </ul>
                  ) : (
                    <div className="muted small"><Check size={11} /> Nothing to push</div>
                  ))}
                  {p.dirty && <div className="push-dirty small"><AlertCircle size={11} /> Uncommitted changes stay local</div>}
                </div>
              </label>
            );
          })}
        </div>
      )}
      <div className="push-popover-foot">
        <button onClick={onClose} disabled={!!pushing}>Cancel</button>
        <button className="primary" onClick={push} disabled={!picked.size || !!pushing}>
          {pushing ? <Loader2 size={13} className="spin" /> : <Upload size={13} />}
          {" "}{pushing ? "Pushing…" : picked.size > 1 ? `Push ${picked.size} repositories` : "Push"}
        </button>
      </div>
    </div>
  );
}

const name = (repo: string) => repo.replace(/\/+$/, "").split("/").pop() ?? repo;
