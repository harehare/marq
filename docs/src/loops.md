# Improvement loops

An improvement loop is work that finds its own next task: something measures the project, files the few changes worth making as board cards, agents do them under checks, and the results feed the next round. Marq has the parts already. This page shows how to put them together, with notes only.

```
schedule ──► Discover ──► board card ──► queued request ──► verify / acceptance ──► review ──► merge
   ▲          (planner)                    (worker)            (separate session)                │
   └────────────── baseline + learnings ◄──────────────────────────────────────────────────────┘
```

Keep the roles apart. The planner finds work and never writes code. The worker does one card in its own worktree. The checker is a different session that reads the card's acceptance criteria and the command results, so no agent grades its own work.

## 1. The loop note

One note says what "better" means and how the cards it produces are done. Marq reads its frontmatter; the text below is for the agents.

```markdown
---
type: loop
title: "Marq test coverage"
enabled: true            # false switches the whole loop off
board: boards/coverage.md
ready: Todo              # cards in this list are queued (default: the first list)
doing: Doing             # queued cards move here (default: a list named Doing / In progress / WIP)
max_active: 1            # requests waiting or running at once (default 1)
max_per_day: 5           # requests started a day: the budget (default 5)
stop_after_failures: 3   # failed checks in a row that stop the loop (default 3)
on_pass: pr              # open a pull request for each card that passes (see below)
done: Done               # passed cards move here (default: a list named Done / Complete / Completed)
project: ~/git/marq
verify: just check
verify_retries: 2
verify_retry: fresh
review: on
sandbox: strict
baseline: loops/coverage-baseline.md   # read by Discover, not by Marq
max_cards: 3             # most cards one Discover run files; also read by Discover
---
## Goal

Raise line coverage of `src-tauri` without slowing `just check` by more than 10%.

## Measure

- `cargo llvm-cov --summary-only` (the TOTAL line)
- `just check`, with its run time

## Off limits

- Do not touch `src-tauri/src/vault.rs` or anything under `.github/`.
- No new dependencies. No test is weakened, skipped or deleted.

## Every card must have

- a command that checks it and the result that passes
- a reason tied to a number or failure from Measure
```

With this note, each tick Marq takes the cards in `ready`, saves each as a request with the worker settings above (`project`, `verify`, `verify_retries`, `verify_retry`, `review`, `sandbox`, `playbook`, `model`, `permission_mode`, `worktree`, and `acceptance`), moves the card to `doing` and queues the request in the [Inbox](inbox.md). A card with a note `review: on` or `review: off` overrides the loop's `review`. `auto_queue: false` keeps the loop's settings but queues nothing by itself.

Nothing is stored apart from the notes. Each request the loop makes carries `loop: <this note>`, and the loop counts its active, today's and failed requests from them.

### Landing passed cards

With `on_pass: pr`, a card's work lands without you. Each request the loop queues starts in a worktree from the latest default branch (`base: latest`, unless the loop note sets `base:`) on a branch named after the card: `loop/` and the ASCII words of its title, such as `loop/add-tests-for-slug`, or the card's id when the title has none (`-2` is added if the name is taken). When the request settles as `verified: passed`, Marq:

1. commits whatever the agent left uncommitted, with the request's title as the message and no trailers (no co-author line);
2. pushes the branch and opens a pull request against the branch the work started from with `gh pr create`;
3. records the pull request as `pr:` in the request and on the session, which leaves Needs review;
4. moves the card to the `done` list with a `PR: <url>` note, or ticks it when the board has no such list;
5. stops the session's agent and removes its worktree. The branch stays for the pull request.

Marq never merges: the pull request is where you review the loop's work. A branch with no changes, a failed push or a `gh` error is reported in the Inbox, and the worktree is kept so you can open the pull request from the Changes panel. Without `on_pass`, passed cards wait in review as before.

When `stop_after_failures` checks in a row fail, the loop sets `enabled: false` and `halted: "..."` in its note and tells you in the Inbox. Look at the failed cards, then set `enabled: true` again. The same applies when the loop cannot run at all (no `project:`, a board that does not exist): it reports the reason once in the Inbox.

## 2. The Discover schedule

A schedule with the `discover` playbook (measure → propose → file):

```markdown
---
type: schedule
title: "Discover: coverage"
every: 1d
enabled: true
project: ~/git/marq
playbook: discover
phase_gate: auto
sandbox: on
---
Run the loop in [[loops/coverage]].
```

Each run measures, files at most `max_cards` cards on the board with their checks, and adds a dated row to the baseline note. It changes no code.

## 3. Doing the cards

The loop note queues the cards by itself. You can also queue one by hand (**Queue** on the card). Give the work a strict check and acceptance criteria in the card, so a card without them cannot pass:

- `verify:` with `verify_retries` and `verify_retry: fresh` keeps a worker going with a clean context.
- `## Acceptance` is checked by a separate session; `review: on` adds an adversarial review.
- `sandbox: strict` limits where the worker can write.

## 4. Baselines

The baseline note is a table the Discover run appends to, so mq can show the trend:

```markdown
---
type: baseline
---
| date | coverage | check time |
| --- | --- | --- |
| 2026-11-29 | 61.2% | 48s |
```

A later run compares its numbers with the last row. A card whose change made a number worse is a regression to file, not a success.

## Guardrails

Start with a person approving every merge, and widen only where the record is good. `on_pass: pr` keeps that: it opens the pull request, and merging stays yours.

| Risk | What to do |
| --- | --- |
| Runaway work | `max_active` and `max_per_day` in the loop note, and `[inbox] parallel` at 1 while the loop is new |
| The same failure again | `stop_after_failures` switches the loop off and tells you; a low `verify_retries` ends one card early |
| Gaming the measure | "No test is weakened, skipped or deleted" in the loop note, and review every card that changes tests |
| Wandering scope | List off-limits paths in the loop note and use `sandbox` |
| Stale ideas | Discover is told to drop what was rejected before. Write the reason on a rejected card |

Review what the loop did with mq over `sessions/`, `reviews/` and the baseline note; the weekly [knowledge proposals](workflows.md#from-learnings-to-the-repository) turn repeated failures into rules for the loop note.
