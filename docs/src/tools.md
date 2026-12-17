# Vault tools for agents

Marq exposes the vault to agents as an MCP server. The tools run in the sidecar and call back into the app. Tools marked "needs approval" show an approval card in the session; the rest are pre-approved.

## Notes

| Tool | Approval | Description |
| --- | --- | --- |
| `search_notes(text)` | no | Full-text line search over the vault (the same search as ⇧⌘F, with its [filters](vault.md#search-filters)) |
| `query_notes(query, glob)` | no | Run mq over vault files, read only |
| `read_note(id)` | no | Read a note by id |
| `list_notes(folder?)` | no | Folders and notes with title, type and status |
| `write_doc(title, content, folder?, path?)` | no | Save a document for you in the vault (`docs/` by default); `path` revises an earlier `type: doc` note |
| `append_learning(text)` | no | Append to the current session's `## Learnings` |
| `set_tags(tags?, remove?, fields?)` | no | File the current session and its request under tags and [keys of your own](vault.md#keys-of-your-own): `tags` are added, `remove` takes tags away, `fields` sets a key to a value or a list (an empty list clears it) |
| `tag_note(note, tags?, remove?, fields?)` | yes | File another note the same way |
| `create_folder(path)` | no | Create a folder |
| `move_note(from, to)` | yes | Move or rename a note or folder, rewriting relative links |
| `trash_note(path)` | yes | Move a note or folder to the Trash |

Moving never overwrites, never leaves the vault, and refuses `sessions/` and dot folders. **Always allow** on an approval covers the rest of the session.

## Sessions

| Tool | Approval | Description |
| --- | --- | --- |
| `list_sessions()` | no | Other sessions: id, title, status, working directory, branch |
| `related_sessions()` | no | Other sessions working on the same thing as this one, with the reasons: `same branch`, `same origin` (started from the same note or card) and `active in the same repository`. Most reasons first |
| `search_sessions(text, project?, since?, limit?)` | no | Past sessions whose note mentions every word (glossary synonyms too, anywhere in the note), best matches first, each with its note path and three best lines. `project` is part of a directory or repository path, `since` a `YYYY-MM-DD` date; the [search filters](vault.md#search-filters) work in `text` too. Read a hit with `read_note` |
| `read_session(session_id)` | no | Another session's status, first prompt and latest result |
| `ask_session_notes(session_id, question)` | no | Ask a question of what a past session recorded, without waking it. A small model (Haiku, or the first model in `[title] models`) answers from that session's note alone and cites its lines; it says so when the note does not cover the question. Read-only. A long note keeps its start and end. The note may be out of date: to ask the session itself, use `send_to_session` |
| `send_to_session(session_id, text, reply?)` | yes | Send a message to another session. Messages start with "Message from another Marq session". With `reply` (default true), the answer to it comes back as a new message when that session finishes the turn |
| `spawn_session(prompt, title?, project?, worktree?, model?, effort?, wait?, timeout_secs?)` | yes | Start a new session on a sub-task, in its own worktree, and wait for its final reply (default and at most 600 s). Not done by then, or with `wait` false, its answer arrives as a new message when it finishes. A session started this way cannot start others, and one session has at most 3 of them working and 10 in all (until Marq restarts) |

## Terminals

| Tool | Approval | Description |
| --- | --- | --- |
| `term_list()` | no | The terminals in Marq's tabs: id, directory, title, whether it has exited, and what its program reports (`status`: idle, working, done, blocked with `kind` permission/question/auth, error; and `msg`) |
| `term_capture(id, lines?)` | no | A terminal's screen and scrollback as plain text, the last `lines` lines (default 200) |
| `term_open(command?, cwd?, title?)` | yes | Open a terminal in a new tab beside yours, running a shell or `command`. `cwd` defaults to where the session works |
| `term_send(id, text?, keys?)` | yes | Type `text` into a terminal, then `keys` by name: enter, tab, escape, backspace, arrows, home, end, pageup, pagedown, delete, space, `ctrl-<letter>` |
| `term_run(command, cwd?, title?, timeout_secs?, lines?)` | yes | Run `command` in a new tab you can watch, wait for it (default 120 s, at most 600) and return its exit code and last lines. Still running then, it stays open |

Commands that agents start run in a login shell without its interactive startup files, so a `.zshrc` that starts tmux or zellij does not take them over. A tab opened this way does not take the focus.

## Follow-ups and progress

| Tool | Approval | Description |
| --- | --- | --- |
| `set_followup(after, note)` | no | Resume this session later: `after` is `5m`, `2h`, `1d` or `1w` (at least five minutes), `note` is what to check and do. Fires once, when the session is idle; five waiting at most |
| `list_followups()` | no | This session's waiting follow-ups, soonest first, with ids |
| `cancel_followup(id)` | no | Cancel a follow-up that has not fired |
| `set_progress(text)` | no | Save progress notes for this session, replacing the earlier ones; given back at every later run. Empty text clears them |

See [Inbox and follow-ups](inbox.md).

## Boards

| Tool | Approval | Description |
| --- | --- | --- |
| `list_boards()` | no | Boards in the vault |
| `read_board(board?, labels?, owner?, done?)` | no | A board's lists and cards; the filters keep only matching cards |
| `search_cards(labels?, owner?, done?)` | no | Cards across all boards by label, owner or done, each with its board and list |
| `board_add_card(…)` | no | Add a card to a list |
| `board_update_card(…)` | no | Move a card, change its owner or title, check it, or add a note |
| `board_add_list(…)` | no | Add a list |
| `write_spec(title, content, path?, verify?)` | no | Save a spec in `specs/`, or revise one; see [Workflows](workflows.md#specs) |
| `spec_to_board(spec)` | no | Put a spec's open tasks on its board as cards linked to the spec |

A board is named by its name, title or path, or left out when there is only one.

