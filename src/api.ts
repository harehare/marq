import { invoke as rawInvoke } from "@tauri-apps/api/core";

/**
 * Backend calls. In development, slow ones are logged (`[ipc]`), and every call is counted in
 * `window.__marqIpc` (`console.table(__marqIpc)` shows which are called most and take longest).
 */
const invoke: typeof rawInvoke = import.meta.env.DEV ? timed : rawInvoke;
type IpcStat = { calls: number; totalMs: number; maxMs: number };
async function timed<T>(cmd: string, args?: Parameters<typeof rawInvoke>[1], opts?: Parameters<typeof rawInvoke>[2]): Promise<T> {
  const t0 = performance.now();
  try {
    return await rawInvoke<T>(cmd, args, opts);
  } finally {
    const ms = performance.now() - t0;
    const w = window as unknown as { __marqIpc?: Record<string, IpcStat> };
    const s = ((w.__marqIpc ??= {})[cmd] ??= { calls: 0, totalMs: 0, maxMs: 0 });
    s.calls++;
    s.totalMs = Math.round(s.totalMs + ms);
    s.maxMs = Math.max(s.maxMs, Math.round(ms));
    if (ms > 100) console.warn(`[ipc] ${cmd} ${Math.round(ms)}ms`);
  }
}

/** A project's environment note: what it names and sets, and whether a repository's variables are trusted. */
export type EnvironmentStatus = { source: string; from_repo: boolean; ports: string[]; vars: [string, string][]; resources: [string, string, string][]; setup: string[]; verify: string | null; trusted: boolean };

/** An environment note's ports, variables and resources as written, for the form editor; `parse_error` when its frontmatter is not valid YAML. */
export type EnvironmentForm = {
  ports: string[]; vars: [string, string][];
  resources: { name: string; create: string; drop: string; env: [string, string][] }[];
  invalid: string[]; parse_error: string | null;
};

export type SearchHit = { path: string; rel: string; title: string | null; lines: [number, string][]; more: number };
/** A past session that matches a search: its best lines, and how many lines matched in all. */
export type SessionHit = {
  id: string; title: string; status: string; project: string; started: string;
  /** The session's note, relative to the vault. */
  note: string; matching_lines: number; matches: { line: number; text: string }[];
};
export type Card = { id: string; title: string; done: boolean; owner: string | null; labels: string[]; notes: string[] };
export type Board = { lists: { name: string; cards: Card[] }[] };
/** How a request's work is checked and run; see docs/workflows.md. */
export type TaskChecks = {
  verify?: string; verifyRetry?: "fresh"; verifyRetries?: number; review?: "on" | "off"; sandbox?: string; phases?: string[]; acceptance?: string;
  /** A playbook's name: its sections are the phases and what each is told. */
  playbook?: string;
  /** A workspace note, for its directories (and project when none is given). */
  workspace?: string;
  /** Directories beyond the project, when not from a workspace. */
  directories?: DirSpec[];
  /** What the request is filed under: `tags` and the user's own keys, each with its value (several separated by commas). */
  fields?: Record<string, string>;
  /** Where the worktree's branch starts: `head` (the project's checkout, the default), `latest` (the default branch, fetched) or a branch name. */
  base?: string;
};
/** A directory beyond the project; `worktree` gives a git repository its own worktree on the session's branch. */
export type DirSpec = { path: string; worktree: boolean };
/** A saved set of directories: `workspaces/<name>.md`. */
export type Workspace = { path: string; rel: string; title: string; project: string | null; directories: DirSpec[]; notes: string };
/** A directory a session got beyond its own: `path` is where the agent works (its worktree, if it has one). */
type ExtraDir = { path: string; source: string; worktree?: Worktree | null };
export type NoteRef = { path: string; rel: string; title: string | null; line: number; text: string };
/** Links into a note, mentions of it that are not links, what it links to, and its `[[links]]` to no note. */
export type NoteLinks = { linked: NoteRef[]; mentions: NoteRef[]; outgoing: string[]; missing: string[] };
export type Schedule = {
  path: string; rel: string; title: string | null; every: string | null; at: string | null; enabled: boolean;
  /** `quiet: true`: a run that ends with NO_REPLY closes without a notification or an Inbox entry. */
  quiet: boolean;
  last_run: string | null; last_session: string | null; next_run: string | null; running: boolean;
};
export type Loop = {
  path: string; rel: string; title: string | null; enabled: boolean; auto_queue: boolean; halted: string | null;
  active: number; max_active: number; today: number; max_per_day: number; failed_in_a_row: number; stop_after: number;
};
export type FileEntry = {
  path: string; id: string | null; rel: string; title: string | null; kind: string | null; status: string | null;
  /** From the frontmatter `tags:` and `aliases:`. */
  tags: string[]; aliases: string[];
  /** Last change, in milliseconds since the epoch. */
  modified: number;
  /** The frontmatter `project:` and `workspace:` as written, and `started:` or `created:`. */
  project?: string | null; workspace?: string | null; created?: string | null;
  /** What it was made for: a document's or a session's request or anchor id. */
  origin?: string | null;
  /** Its values for the frontmatter keys of the user's own (`[organize] keys`). */
  fields?: Record<string, string[]>;
};
export type Anchor = { id: string; line: number };
export type FileResult = { file: string | null; items: string[] };
/** A session working on the same thing as another, and why (`same branch`, `same origin`, `active in the same repository`). */
export type RelatedSession = { id: string; title: string; status: string; branch: string | null; reasons: string[] };

export type Verification = "pass" | "fail" | "running" | "none";

export type SessionInfo = {
  id: string;
  title: string;
  origin: string;
  origin_path: string;
  cwd: string;
  started: string;
  status: string;
  path: string;
  worktree: Worktree | null;
  /** Directories beyond `cwd`, from a workspace or the request. */
  dirs?: ExtraDir[];
  /** The workspace note its request named, relative to the vault. */
  workspace?: string | null;
  /** What it is filed under, from its request: `tags` and the user's own keys. */
  fields?: Record<string, string[]>;
  additions: number | null;
  deletions: number | null;
  /** `done` or `pr` once reviewed. */
  review: string | null;
  pr_url: string | null;
  /** The state of its checks, from the `marq_verify` lines. */
  verification?: Verification;
  /** The latest adversarial review's report note, relative to the vault. */
  review_report?: string | null;
  /** The board card it was started from, as `<board path>#<card id>`. */
  card?: string | null;
  /** Set on a check or review session: the session it checks. */
  verifies?: string | null;
  /** Set on a session another session started: the session that started it. */
  spawned_by?: string | null;
  /** How full the context was at the end of the latest turn, 0 to 1, when the agent reports it. */
  context?: number | null;
  /** A Claude alias or `ollama:<name>`; empty for the default. */
  model?: string | null;
  effort?: string | null;
  permission_mode?: string | null;
  /** The agent backend; empty for Claude. */
  agent?: string | null;
};
export type Worktree = { repo: string; path: string; branch: string; base: string; base_branch: string };
type FileChange = { path: string; status: string; additions: number; deletions: number; hash: string };
/** What pushing one repository's current branch would send. */
export type PushPlan = {
  repo: string;
  /** Null on a detached HEAD, which cannot be pushed. */
  branch: string | null;
  /** `origin/<branch>`. */
  target: string;
  /** False when the push creates the remote branch. */
  tracked: boolean;
  /** Commits not on the remote yet, newest first (at most 20). */
  commits: string[];
  ahead: number;
  /** Uncommitted changes, which the push leaves behind. */
  dirty: boolean;
};
export type Changes = { files: FileChange[]; additions: number; deletions: number; commits: string[]; dirty: boolean; upstream: string | null; ahead: number; branch: string | null };
/** How a kind of task is done: a note in playbooks/ (or one that comes with Marq) whose sections are the phases. */
export type Playbook = {
  name: string; title: string; description: string; rules: string; builtin: boolean; gate: string | null;
  phases: { name: string; instructions: string; model: string | null; effort: string | null }[];
};
export type SlashCommand = { name: string; description: string; argumentHint: string; aliases?: string[]; builtin?: boolean; /** Which agent's folder it was found in, when read from disk. */ source?: string };
export type Approval = {
  request_id: string;
  session_id: string;
  tool_name: string;
  input: any;
  title: string | null;
  reason: string | null;
};
/** A document a session saved with `write_doc`. */
export type SessionDoc = { path: string; rel: string; title: string | null; updated?: string };
// Agent SDK messages plus marq_meta / marq_user / marq_approval / marq_exit.
export type SessionEvent = { type: string; [k: string]: any };

export type ModelOption = { value: string; label: string; description?: string; efforts?: string[]; default?: boolean };

export type AgentInfo = {
  id: string; label: string; command: string; args: string[]; installed: boolean;
  /** Built into Marq, as opposed to added in config.toml. */
  builtin: boolean;
  default_command: string; default_args: string[];
};

export const api = {
  listFiles: (vault: string) => invoke<FileEntry[]>("list_files", { vault }),
  readNote: (vault: string, path: string) => invoke<string>("read_note", { vault, path }),
  writeNote: (vault: string, path: string, content: string) => invoke<void>("write_note", { vault, path, content }),
  /** Files outside the vault: read first, and only a file that was read can be written. */
  readFile: (path: string) => invoke<string>("read_file", { path }),
  writeFile: (path: string, content: string) => invoke<void>("write_file", { path, content }),
  createNote: (vault: string, rel: string, kind: string) => invoke<string>("create_note", { vault, rel, kind }),
  /** A new untitled note in notes/, or a scratch memo in scratch/; returns its path. */
  createUntitled: (vault: string, scratch: boolean) => invoke<string>("create_untitled", { vault, scratch }),
  /** Deletes an untitled note or scratch memo with nothing in it. */
  discardUntitled: (vault: string, path: string) => invoke<boolean>("discard_untitled", { vault, path }),
  sweepScratch: (vault: string) => invoke<{ removed: string[]; trashed: string[] }>("sweep_scratch", { vault }),
  /** Keeps a scratch memo as a note at `to` (relative to the vault). */
  keepScratch: (vault: string, from: string, to: string) =>
    invoke<{ to: string; moved: { from: string; to: string }[]; relinked: string[] }>("keep_scratch", { vault, from, to }),
  pinMqOutput: (vault: string, path: string, line: number, output: string) =>
    invoke<string>("pin_mq_output", { vault, path, line, output }),
  noteAnchors: (content: string) => invoke<Anchor[]>("note_anchors", { content }),
  mqEval: (vault: string, query: string, opts: { content?: string; glob?: string; base?: string; aggregate: boolean }) =>
    invoke<FileResult[]>("mq_eval", { vault, query, ...opts }),
  runFromNote: (vault: string, path: string, line: number, options?: {
    intent?: string; instruction?: string; project?: string; worktree?: boolean; model?: string;
    excerpt?: { text: string; from: number; to: number };
  }) =>
    invoke<{ session_id: string; content: string }>("run_from_note", { vault, path, line, options }),
  renameSession: (vault: string, sessionId: string, title: string) => invoke<void>("rename_session", { vault, sessionId, title }),
  /** Sends text from session `from` to `to` for the user; with `reply`, the answer comes back to `from`. */
  forwardMessage: (vault: string, from: string, to: string, text: string, reply: boolean) =>
    invoke<void>("forward_message", { vault, from, to, text, reply }),
  sendMessage: (vault: string, sessionId: string, text: string) =>
    invoke<void>("send_message", { vault, sessionId, text }),
  /** An empty string is the default. Takes effect from the session's next turn. */
  setSessionOptions: (vault: string, sessionId: string, o: { model?: string; effort?: string; permissionMode?: string }) =>
    invoke<void>("set_session_options", { vault, sessionId, ...o }),
  stopSession: (sessionId: string) => invoke<boolean>("stop_session", { sessionId }),
  resumeSession: (vault: string, sessionId: string) => invoke<void>("resume_session", { vault, sessionId }),
  sessionEvents: (vault: string, sessionId: string) => invoke<SessionEvent[]>("session_events", { vault, sessionId }),
  relatedSessions: (vault: string, sessionId: string) => invoke<RelatedSession[]>("related_sessions", { vault, sessionId }),
  listSessions: (vault: string, origin?: string) => invoke<SessionInfo[]>("list_sessions", { vault, origin }),
  /** With `autoTitle`, a small model names the task and `title` is the fallback. */
  newTask: (vault: string, task: {
    title: string; prompt: string; project: string; permissionMode?: string; model?: string; effort?: string; agent?: string; carryChanges: boolean; worktree: boolean; autoTitle: boolean;
  } & TaskChecks) =>
    invoke<{ session_id: string; title: string; content: string }>("new_task", { vault, task }),
  /** Agents a task can run on: Claude, and others that speak ACP. */
  listAgents: () => invoke<AgentInfo[]>("list_agents"),
  environmentStatus: (vault: string, project: string) => invoke<EnvironmentStatus | null>("environment_status", { vault, project }),
  environmentForm: (text: string) => invoke<EnvironmentForm>("environment_form", { text }),
  createEnvironmentNote: (vault: string, project: string) => invoke<string>("create_environment_note", { vault, project }),
  createEnvironmentFile: (project: string) => invoke<string>("create_environment_file", { project }),
  trustEnvironment: (project: string) => invoke<void>("trust_environment", { project }),
  /** Saves the task as a request note in the Inbox without running it; returns its path in the vault. */
  saveTask: (vault: string, task: {
    title: string; prompt: string; project: string; permissionMode?: string; model?: string; effort?: string; agent?: string; carryChanges: boolean; worktree: boolean; autoTitle: boolean;
  } & TaskChecks) => invoke<string>("save_task", { vault, task }),
  /** One request on 2 to 4 runs, each in its own worktree. A run is a Claude model, or another agent (which runs on its own model). */
  newTaskCompare: (vault: string, task: {
    title: string; prompt: string; project: string; permissionMode?: string; carryChanges: boolean; worktree: boolean; autoTitle: boolean;
  } & TaskChecks, targets: { agent?: string; model?: string; effort?: string }[]) =>
    invoke<{ request: string; sessions: { session_id: string; title: string }[] }>("new_task_compare", { vault, task, targets }),
  /** `answers`: for AskUserQuestion, question text -> chosen label(s), comma-separated. */
  answerApproval: (requestId: string, allow: boolean, always: boolean, message?: string, answers?: Record<string, string>) =>
    invoke<void>("answer_approval", { requestId, allow, always, message, answers }),
  listApprovals: (sessionId?: string) => invoke<Approval[]>("list_approvals", { sessionId }),
  listCommands: (vault: string, opts: { cwd?: string; sessionId?: string }) =>
    invoke<SlashCommand[]>("list_commands", { vault, ...opts }),
  sessionCheckout: (vault: string, sessionId: string) => invoke<Worktree | null>("session_checkout", { vault, sessionId }),
  /** The session's other directories that have no worktree, one checkout per git repository. */
  sessionDirCheckouts: (vault: string, sessionId: string) => invoke<Worktree[]>("session_dir_checkouts", { vault, sessionId }),
  sessionChanges: (vault: string, sessionId: string, repo?: string) => invoke<Changes>("session_changes", { vault, sessionId, repo }),
  sessionFileDiff: (vault: string, sessionId: string, file: string, repo?: string, ignoreWhitespace?: boolean) =>
    invoke<string>("session_file_diff", { vault, sessionId, file, repo, ignoreWhitespace }),
  sessionCommit: (vault: string, sessionId: string, message: string, repo?: string) =>
    invoke<string>("session_commit", { vault, sessionId, message, repo }),
  setSessionReview: (vault: string, sessionId: string, state: "done" | "open") =>
    invoke<void>("set_session_review", { vault, sessionId, state }),
  sessionPush: (vault: string, sessionId: string, repo?: string) => invoke<string>("session_push", { vault, sessionId, repo }),
  /** For a session without a worktree: what Push would send from its project and the workspace's other repositories. */
  sessionPushPlan: (vault: string, sessionId: string) => invoke<PushPlan[]>("session_push_plan", { vault, sessionId }),
  /** For a session without a worktree: pushes the current branch of its project, or of `repo` (a `PushPlan.repo`). */
  sessionPushCwd: (vault: string, sessionId: string, repo?: string) => invoke<string>("session_push_cwd", { vault, sessionId, repo }),
  /** The first line of `message` is the PR title, the rest its body. */
  sessionCreatePr: (vault: string, sessionId: string, message: string, repo?: string) =>
    invoke<string>("session_create_pr", { vault, sessionId, message, repo }),
  sessionRenameBranch: (vault: string, sessionId: string, branch: string, repo?: string) =>
    invoke<Worktree>("session_rename_branch", { vault, sessionId, branch, repo }),
  /** What an environment note's resources made for the session is dropped; returns what could not be. */
  sessionReleaseResources: (vault: string, sessionId: string) => invoke<string[]>("session_release_resources", { vault, sessionId }),
  sessionRemoveWorktree: (vault: string, sessionId: string, repo?: string) => invoke<void>("session_remove_worktree", { vault, sessionId, repo }),
  listWorkspaces: (vault: string) => invoke<Workspace[]>("list_workspaces", { vault }),
  /** Saves the directories as `workspaces/<title>.md`; returns its path. */
  createWorkspace: (vault: string, title: string, project: string, directories: DirSpec[]) =>
    invoke<string>("create_workspace", { vault, title, project, directories }),
  /** Overwrites a workspace note's project and directories; the rest of the note stays. */
  updateWorkspace: (path: string, project: string, directories: DirSpec[]) =>
    invoke<void>("update_workspace", { path, project, directories }),
  openIn: (path: string, app: "finder" | "vscode" | "reveal") => invoke<void>("open_in", { path, app }),
  deleteSession: (vault: string, sessionId: string, removeWorktree: boolean, deleteBranch: boolean) =>
    invoke<void>("delete_session", { vault, sessionId, removeWorktree, deleteBranch }),
  deleteNote: (vault: string, path: string) => invoke<void>("delete_note", { vault, path }),
  listDirs: (vault: string) => invoke<string[]>("list_dirs", { vault }),
  createFolder: (vault: string, path: string) => invoke<string>("create_folder", { vault, path }),
  /** Moves or renames a note or folder (relative paths) and rewrites relative links. */
  movePath: (vault: string, from: string, to: string) =>
    invoke<{ to: string; moved: { from: string; to: string }[]; relinked: string[] }>("move_path", { vault, from, to }),
  inboxList: (vault: string) => invoke<InboxEvent[]>("inbox_list", { vault }),
  /** Marks one event, or every pending event of a session, as done or dismissed. */
  inboxResolve: (a: { id?: string; sessionId?: string; status?: "done" | "dismissed" }) =>
    invoke<void>("inbox_resolve", { id: a.id ?? null, sessionId: a.sessionId ?? null, status: a.status ?? "done" }),
  /** Queues a request saved for later; it starts when there is room. */
  inboxQueueRequest: (path: string, title: string) => invoke<boolean>("inbox_queue_request", { path, title }),
  inboxClear: () => invoke<void>("inbox_clear"),
  setNoteStatus: (vault: string, path: string, status: string) => invoke<void>("set_note_status", { vault, path, status }),
  recentProjects: (vault: string) => invoke<string[]>("recent_projects", { vault }),
  /** Documents a session's task produced (`write_doc`), newest first. */
  sessionDocs: (vault: string, sessionId: string) => invoke<SessionDoc[]>("session_docs", { vault, sessionId }),
  terminalOpen: (id: string, cwd: string, cols: number, rows: number, command?: string) =>
    invoke<void>("terminal_open", { id, cwd, cols, rows, command }),
  /** `expanded`: each word the glossary or aliases widened, with what it also matched (the word first). */
  searchText: (vault: string, query: string, includeSessions: boolean) =>
    invoke<{ hits: SearchHit[]; expanded: string[][] }>("search_text", { vault, query, includeSessions }),
  /** Past sessions that mention every word, best matches first; `project` is part of a directory, `since` a YYYY-MM-DD date. */
  searchSessions: (vault: string, query: string, project?: string, since?: string) =>
    invoke<{ hits: SessionHit[]; expanded: string[][] }>("search_sessions", { vault, query, project, since }),
  /** glossary.md, created with an example entry when missing. */
  /** instructions.md, created with an explanation when missing. */
  instructionsPath: (vault: string) => invoke<string>("instructions_path", { vault }),
  glossaryPath: (vault: string) => invoke<string>("glossary_path", { vault }),
  /** Marks a knowledge note as checked by the user. */
  knowledgeReview: (vault: string, path: string) => invoke<void>("knowledge_review", { vault, path }),
  /** The daily schedule that merges learnings into knowledge notes; created the first time. */
  knowledgeGardening: (vault: string) => invoke<string>("knowledge_gardening", { vault }),
  /** The weekly schedule that writes reviewed knowledge into a project's CLAUDE.md and skills; off until its project is set. */
  knowledgeHardening: (vault: string) => invoke<string>("knowledge_hardening", { vault }),
  knowledgePromotion: (vault: string) => invoke<string>("knowledge_promotion", { vault }),
  newSpec: (vault: string, title: string) => invoke<string>("new_spec", { vault, title }),
  listPlaybooks: (vault: string) => invoke<Playbook[]>("list_playbooks", { vault }),
  /** Writes playbooks/<name>.md to edit: a copy of Marq's own playbook of that name, else a template. Returns its path. */
  newPlaybook: (vault: string, title: string) => invoke<string>("new_playbook", { vault, title }),
  /** Puts a spec's open tasks on its board; returns the board's path and how many cards were added. */
  specToBoard: (vault: string, path: string) => invoke<{ board: string; added: number }>("spec_to_board", { vault, path }),
  noteLinks: (vault: string, path: string) => invoke<NoteLinks>("note_links", { vault, path }),
  /** The note a `[[target]]` names; with `create`, a new note under notes/ when there is none. */
  wikilinkOpen: (vault: string, target: string, create: boolean) => invoke<string | null>("wikilink_open", { vault, target, create }),
  /** Saves (overwrites) `queries/<name>.md`. */
  /** `agent`: the prompt an agent started from the results begins with; `agentEach`: one session per file. */
  saveQuery: (vault: string, name: string, query: string, glob: string, aggregate: boolean, agent?: string, agentEach?: boolean) =>
    invoke<string>("save_query", { vault, name, query, glob, aggregate, agent, agentEach }),
  boardCreate: (vault: string, name: string) => invoke<string>("board_create", { vault, name }),
  boardRead: (vault: string, path: string) => invoke<Board>("board_read", { vault, path }),
  boardAdd: (vault: string, path: string, title: string, list?: string) => invoke<Card>("board_add", { vault, path, title, list }),
  boardUpdate: (vault: string, path: string, id: string,
    change: { list?: string; index?: number; owner?: string; title?: string; done?: boolean; labels?: string[]; note?: string; remove_note?: number }) =>
    invoke<Card>("board_update", { vault, path, id, change }),
  boardRemove: (vault: string, path: string, id: string) => invoke<void>("board_remove", { vault, path, id }),
  /** `op`: add, rename (to `to`), left, right, move (to index `to`) or remove. */
  boardList: (vault: string, path: string, op: string, name: string, to?: string) =>
    invoke<void>("board_list", { vault, path, op, name, to }),
  /** Tells the backend which vault's schedules and inbox to work on. */
  automationWatch: (vault: string) => invoke<void>("automation_watch", { vault }),
  schedulesList: (vault: string) => invoke<Schedule[]>("schedules_list", { vault }),
  /** `when`: an interval (30m, 2h, 1d) or a daily time (09:00). */
  scheduleCreate: (vault: string, title: string, when: string, prompt: string, project: string, query?: string) =>
    invoke<string>("schedule_create", { vault, title, when, prompt, project, query }),
  /** The session id, or null when the schedule's query found nothing. */
  scheduleRun: (vault: string, path: string) => invoke<string | null>("schedule_run", { vault, path }),
  loopsList: (vault: string) => invoke<Loop[]>("loops_list", { vault }),
  loopSetEnabled: (vault: string, path: string, enabled: boolean) => invoke<void>("loop_set_enabled", { vault, path, enabled }),
  scheduleSetEnabled: (vault: string, path: string, enabled: boolean) => invoke<void>("schedule_set_enabled", { vault, path, enabled }),
  readConfig: () => invoke<Record<string, unknown>>("read_config"),
  /** Creates ~/.marq/config.toml from a template if missing. */
  configPath: () => invoke<string>("config_path"),
  /** Sets `section.key` values in config.toml, keeping its comments; null removes a key. */
  writeConfig: (changes: Record<string, unknown>) => invoke<void>("write_config", { changes }),
  shells: () => invoke<string[]>("shells"),
  terminalWrite: (id: string, data: string) => invoke<void>("terminal_write", { id, data }),
  /** The user has seen what the terminal's program finished or failed with. */
  terminalAck: (id: string) => invoke<void>("terminal_ack", { id }),
  /** A running terminal's history and screen, to start showing it; data events up to `seq` are in it. */
  terminalSnapshot: (id: string) => invoke<TermSnapshot>("terminal_snapshot", { id }),
  terminalList: () => invoke<TermInfo[]>("terminal_list"),
  /** The terminal's screen and history in a new scratch memo; returns its path. */
  terminalCaptureNote: (vault: string, id: string, title: string) => invoke<string>("terminal_capture_note", { vault, id, title }),
  terminalResize: (id: string, cols: number, rows: number) => invoke<void>("terminal_resize", { id, cols, rows }),
  terminalClose: (id: string) => invoke<void>("terminal_close", { id }),
  /** `ollama:<name>` for each model the local Ollama has; rejects when Ollama is not running. */
  /** The models an agent (empty: Claude) lists for this login, with the efforts each supports. */
  agentModels: (agent?: string) => invoke<ModelOption[]>("agent_models", { agent }),
  ollamaModels: () => invoke<string[]>("ollama_models"),
  sessionOrigin: (vault: string, sessionId: string) =>
    invoke<{ path: string; line: number } | null>("session_origin", { vault, sessionId }),
};

export const INBOX_QUERY = `import "yaml"
| let fm = yaml::yaml_parse(to_text(first(.)))
| if (fm["status"] == "todo"): s"\${fm["title"]}"`;

/** Something that wants your attention, kept in the vault's `.marq/inbox.json` until handled. */
export type InboxEvent = {
  id: string;
  kind: "approval" | "result" | "error" | "schedule" | "request" | "followup" | "card";
  title: string;
  body: string;
  session_id: string | null;
  /** For a schedule or request, the path of its note; for a card, the board's path, `#` and the card id. */
  source: string;
  status: "pending" | "running" | "failed" | "done" | "dismissed";
  created: string;
  updated: string;
};

/** What a program in a terminal reports about itself (OSC 7501). `id` is empty for the program's own record. */
export type TermState = "idle" | "working" | "done" | "blocked" | "error";
export type TermRecord = {
  id: string; state: TermState; kind?: "permission" | "question" | "auth"; progress?: number;
  app?: string; title?: string; msg?: string;
};
export type TermInfo = {
  id: string; cwd: string; command?: string; title: string; started: number; exited: boolean; code?: number; status?: TermRecord;
};
export type TermSnapshot = { seq: number; data: string; info: TermInfo };
