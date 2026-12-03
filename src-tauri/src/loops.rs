//! Improvement loops: a `type: loop` note says what to do with the cards that agents (the Discover
//! playbook, see `workflows.md`) file on a board, and Marq queues them on its own.
//!
//! Every tick, for each enabled loop, cards in its `ready` list become requests in the inbox, so
//! they run one after the other with the checks written in the loop note. Nothing is stored apart
//! from the notes: what is running, what was started today and how the last cards ended are read
//! from the requests that carry `loop: <this note>`. Three things stop it:
//!
//! - `max_active` (default 1): requests of the loop waiting or running at once
//! - `max_per_day` (default 5): requests the loop starts a day, its budget
//! - `stop_after_failures` (default 3): this many failed checks in a row switch the loop off and
//!   tell the user in the inbox, with the reason in `halted:`
//!
//! With `on_pass: pr`, a card's work lands on its own once its checks pass (see `land`): the request
//! starts on a branch named after the card, from the latest default branch; when it settles as
//! `verified: passed`, Marq commits what is left, pushes, opens a pull request with gh, moves the card
//! to the done list and removes the worktree.

use std::path::Path;

use tauri::{AppHandle, Emitter};

use crate::error::{Error, Result};
use crate::{boards, vault, NewTask};

const DEFAULT_ACTIVE: usize = 1;
const DEFAULT_PER_DAY: usize = 5;
const DEFAULT_STOP_AFTER: usize = 3;

/// A loop's settings, from its note's frontmatter.
#[derive(Debug, PartialEq)]
struct Settings {
    enabled: bool,
    auto_queue: bool,
    board: String,
    ready: Option<String>,
    doing: Option<String>,
    max_active: usize,
    max_per_day: usize,
    stop_after: usize,
    /// `on_pass: pr`: a passed card is committed, pushed and opened as a pull request.
    on_pass_pr: bool,
    /// The list passed cards move to (default: a list named Done / Complete / Completed).
    done: Option<String>,
}

fn settings(text: &str) -> Settings {
    let get = |k: &str| vault::fm_get(text, k).filter(|v| !v.is_empty());
    let num = |k: &str, d: usize| get(k).and_then(|v| v.parse().ok()).unwrap_or(d);
    Settings {
        enabled: get("enabled").as_deref() != Some("false"),
        auto_queue: get("auto_queue").as_deref() != Some("false"),
        board: get("board").unwrap_or_default(),
        ready: get("ready"),
        doing: get("doing"),
        max_active: num("max_active", DEFAULT_ACTIVE).max(1),
        max_per_day: num("max_per_day", DEFAULT_PER_DAY),
        stop_after: num("stop_after_failures", DEFAULT_STOP_AFTER).max(1),
        on_pass_pr: get("on_pass").is_some_and(|v| v.trim().eq_ignore_ascii_case("pr")),
        done: get("done"),
    }
}

/// What the loop's requests say about it.
#[derive(Debug, Default, PartialEq)]
struct Tally {
    /// Waiting or running.
    active: usize,
    /// Started today.
    today: usize,
    /// Checks that failed one after the other, latest first.
    failed_in_a_row: usize,
    /// The cards that already have a request, as `<board>#<id>`.
    carded: Vec<String>,
}

/// `requests`: (created, status, verified, card) of each request that names the loop.
fn tally(requests: &mut Vec<(String, String, String, Option<String>)>, today: &str) -> Tally {
    requests.sort_by(|a, b| b.0.cmp(&a.0));
    let mut t = Tally::default();
    let mut streak = true;
    for (created, status, verified, card) in requests.iter() {
        if matches!(status.as_str(), "todo" | "running") {
            t.active += 1;
        }
        if created.starts_with(today) {
            t.today += 1;
        }
        match verified.as_str() {
            "failed" if streak => t.failed_in_a_row += 1,
            "" => {}
            _ => streak = false,
        }
        t.carded.extend(card.clone());
    }
    t
}

fn tally_of(vault: &Path, rel: &str) -> Tally {
    let mut requests: Vec<_> = vault::list_files(vault)
        .into_iter()
        .filter(|f| f.kind.as_deref() == Some("request"))
        .filter_map(|f| {
            let text = crate::vault::read_text(&f.path).ok()?;
            (vault::fm_get(&text, "loop").as_deref() == Some(rel)).then(|| {
                (
                    vault::fm_get(&text, "created").unwrap_or_default(),
                    vault::fm_get(&text, "status").unwrap_or_default(),
                    vault::fm_get(&text, "verified").unwrap_or_default(),
                    crate::session::card_of(&text),
                )
            })
        })
        .collect();
    tally(&mut requests, &vault::now()[..10])
}

/// The card as a prompt, like a board's **Queue** makes it.
fn card_prompt(c: &boards::Card, board: &str, list: &str) -> String {
    let mut out = vec![c.title.clone()];
    out.extend(c.notes.iter().filter(|n| !n.starts_with("review:")).map(|n| format!("- {n}")));
    out.push(String::new());
    out.push(format!("(Card {} on the board {board}, list {list}. Keep it up to date with board_update_card as you work.)", c.id));
    out.join("\n")
}

/// Queues what the loop may start now. Returns how many requests it queued.
pub fn run(app: &AppHandle, vault: &Path, rel: &str) -> Result<usize> {
    let path = vault.join(rel);
    let text = crate::vault::read_text(&path)?;
    let s = settings(&text);
    if !s.enabled || !s.auto_queue {
        return Ok(0);
    }
    let get = |k: &str| vault::fm_get(&text, k).filter(|v| !v.is_empty());
    let title = get("title").unwrap_or_else(|| rel.to_string());
    let tally = tally_of(vault, rel);

    if tally.failed_in_a_row >= s.stop_after {
        let why = format!("{} checks failed in a row", tally.failed_in_a_row);
        let t = vault::fm_set(&vault::fm_set(&text, "enabled", "false"), "halted", &serde_json::to_string(&why).unwrap());
        std::fs::write(&path, t)?;
        crate::inbox::enqueue(app, "error", &format!("error:loop:{rel}"), &format!("Loop stopped: {title}"), &format!("{why}. Look at the failed cards, then switch the loop back on."), None);
        return Ok(0);
    }
    let room = s.max_active.saturating_sub(tally.active).min(s.max_per_day.saturating_sub(tally.today));
    if room == 0 {
        return Ok(0);
    }
    let project = get("project").ok_or_else(|| Error::Other(format!("{rel} has no project:")))?;
    let board_path = vault::resolve(vault, &s.board)?;
    let board = boards::read(&board_path)?;
    let ready = match &s.ready {
        Some(l) => board.lists.iter().find(|x| x.name.eq_ignore_ascii_case(l)),
        None => board.lists.first(),
    }
    .ok_or_else(|| Error::Other(format!("{} has no list to take cards from", s.board)))?;
    let doing = s.doing.clone().or_else(|| {
        board.lists.iter().find(|l| matches!(l.name.trim().to_lowercase().as_str(), "doing" | "in progress" | "wip")).map(|l| l.name.clone())
    });

    let mut queued = 0;
    for c in ready.cards.iter().filter(|c| !c.done).take(room + tally.carded.len()) {
        if queued == room {
            break;
        }
        if tally.carded.contains(&format!("{}#{}", s.board, c.id)) {
            continue;
        }
        let review = c.notes.iter().find_map(|n| n.strip_prefix("review:").map(|r| r.trim().to_string())).or_else(|| get("review"));
        let mut extra = vec![("loop".to_string(), rel.to_string())];
        if s.on_pass_pr {
            extra.push(("branch".to_string(), branch_for(c)));
        }
        extra.extend(["verify_timeout", "verify_model", "phase_gate"].iter().filter_map(|k| Some((k.to_string(), get(k)?))));
        let task = NewTask {
            title: c.title.clone(),
            prompt: card_prompt(c, &s.board, &ready.name),
            project: project.clone(),
            permission_mode: get("permission_mode"),
            model: get("model"),
            agent: get("agent"),
            worktree: get("worktree").as_deref() != Some("false"),
            auto_title: false,
            verify: get("verify"),
            verify_retry: get("verify_retry"),
            verify_retries: get("verify_retries").and_then(|v| v.parse().ok()),
            review,
            sandbox: get("sandbox").or_else(crate::workflow::unattended_sandbox),
            playbook: get("playbook"),
            acceptance: get("acceptance"),
            // A pull request goes to the default branch, so the work starts from its latest tip.
            base: get("base").or_else(|| s.on_pass_pr.then(|| "latest".to_string())),
            extra,
            ..Default::default()
        };
        let request = crate::write_request(&vault.to_string_lossy(), task)?;
        // Taken off the ready list first, so the same card is not queued twice.
        if let Some(d) = doing.as_ref().filter(|d| !d.eq_ignore_ascii_case(&ready.name)) {
            boards::update(&board_path, &c.id, boards::Change { list: Some(d.clone()), ..Default::default() })?;
        }
        crate::inbox::enqueue(app, "request", &vault.join(&request).to_string_lossy(), &c.title, "", None);
        queued += 1;
    }
    if queued > 0 {
        crate::automation::drain_now(app);
    }
    Ok(queued)
}

/// The branch a card's work goes on: `loop/` and the card's title in ASCII words, or its id.
fn branch_for(c: &boards::Card) -> String {
    let words: Vec<String> = c
        .title
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .take(6)
        .map(str::to_lowercase)
        .collect();
    let name = if words.is_empty() { c.id.to_lowercase() } else { words.join("-") };
    format!("loop/{name}")
}

/// The list a passed card moves to: `done:`, else one named like Done.
fn done_list(board: &boards::Board, s: &Settings) -> Option<String> {
    match &s.done {
        Some(d) => board.lists.iter().find(|l| l.name.eq_ignore_ascii_case(d)),
        None => board.lists.iter().find(|l| matches!(l.name.trim().to_lowercase().as_str(), "done" | "complete" | "completed")),
    }
    .map(|l| l.name.clone())
}

/// Called when a session settles as `verified: passed`. If its request belongs to a loop with
/// `on_pass: pr`, lands the work in the background: commit, push, pull request, card to done,
/// worktree removed. Failures are reported in the inbox and leave the worktree for the user.
pub fn on_passed(app: &AppHandle, vault: &Path, meta: &crate::session::SessionMeta) {
    let Some(request) = crate::session::find_origin(vault, meta) else { return };
    let Ok(text) = crate::vault::read_text(&request) else { return };
    let Some(rel) = vault::fm_get(&text, "loop").filter(|l| !l.is_empty()) else { return };
    // Landed already (a check that settled twice).
    if vault::fm_get(&text, "pr").is_some_and(|p| !p.is_empty()) {
        return;
    }
    let Ok(loop_text) = crate::vault::read_text(vault.join(&rel)) else { return };
    let s = settings(&loop_text);
    if !s.on_pass_pr {
        return;
    }
    let (app, vault, id, title) = (app.clone(), vault.to_path_buf(), meta.id.clone(), meta.title.clone());
    tauri::async_runtime::spawn_blocking(move || {
        if let Err(e) = land(&app, &vault, &id, &request, &rel, &s) {
            crate::inbox::enqueue(
                &app,
                "error",
                &format!("error:loop-pr:{id}"),
                &format!("Pull request not opened: {title}"),
                &format!("{e}. The worktree is kept; open the pull request from the Changes panel."),
                None,
            );
        }
    });
}

fn land(app: &AppHandle, vault: &Path, id: &str, request: &Path, rel: &str, s: &Settings) -> Result<()> {
    let wt = crate::session::current_worktree(vault, id)?.ok_or_else(|| Error::Other("the session has no worktree".into()))?;
    let text = crate::vault::read_text(request)?;
    let card = crate::session::card_of(&text);
    let title = vault::fm_get(&text, "title").filter(|t| !t.is_empty()).unwrap_or_else(|| id.to_string());
    let changes = crate::git::changes(&wt)?;
    if changes.dirty {
        // Only the title: no trailers, so the commit carries no co-author line.
        crate::git::commit_all(&wt, &title)?;
    } else if changes.commits.is_empty() {
        return Err(Error::Other("the checks passed but the branch has no changes".into()));
    }
    let mut body = vec![];
    if let Some(c) = &card {
        body.push(format!("Card `{c}` of the loop `{rel}`."));
    }
    body.push(format!("Created from Marq session `{id}`."));
    let url = crate::git::create_pr(&wt, &title, &body.join("\n\n"))?;

    std::fs::write(request, vault::fm_set(&text, "pr", &serde_json::to_string(&url).unwrap()))?;
    let _ = app.emit("vault://changed", serde_json::json!({"path": request}));
    let _ = crate::session::set_review(vault, id, "pr", Some(&url));
    let _ = app.emit("sessions://changed", id);

    if let Some((board_rel, card_id)) = card.as_deref().and_then(|c| c.rsplit_once('#')) {
        let board_path = vault::resolve(vault, board_rel)?;
        let board = boards::read(&board_path)?;
        let change = match done_list(&board, s) {
            Some(list) => boards::Change { list: Some(list), note: Some(format!("PR: {url}")), ..Default::default() },
            None => boards::Change { done: Some(true), note: Some(format!("PR: {url}")), ..Default::default() },
        };
        boards::update(&board_path, card_id, change)?;
        let _ = app.emit("vault://changed", serde_json::json!({"path": board_path}));
    }
    // Everything is committed, so the worktree is clean and goes; the branch stays with the PR.
    let left = crate::retire_session(app, vault, id);
    if !left.is_empty() {
        eprintln!("loop {rel}: {}", left.join("; "));
    }
    Ok(())
}

/// Every loop with what it has used today, for the sidebar.
pub fn list(vault: &Path) -> Vec<serde_json::Value> {
    vault::list_files(vault)
        .into_iter()
        .filter(|f| f.kind.as_deref() == Some("loop"))
        .map(|f| {
            let text = crate::vault::read_text(&f.path).unwrap_or_default();
            let s = settings(&text);
            let t = tally_of(vault, &f.rel);
            serde_json::json!({
                "path": f.path,
                "rel": f.rel,
                "title": f.title,
                "enabled": s.enabled,
                "auto_queue": s.auto_queue,
                "halted": vault::fm_get(&text, "halted").filter(|h| !h.is_empty()),
                "active": t.active,
                "max_active": s.max_active,
                "today": t.today,
                "max_per_day": s.max_per_day,
                "failed_in_a_row": t.failed_in_a_row,
                "stop_after": s.stop_after,
            })
        })
        .collect()
}

/// Switches a loop on or off. Switching on clears the reason it was stopped.
pub fn set_enabled(path: &Path, on: bool) -> Result<()> {
    let text = crate::vault::read_text(path)?;
    let mut text = vault::fm_set(&text, "enabled", &on.to_string());
    if on {
        text = vault::fm_set(&text, "halted", "\"\"");
    }
    std::fs::write(path, text)?;
    Ok(())
}

/// Every enabled loop, once per tick.
pub fn tick(app: &AppHandle, vault: &Path) {
    for f in vault::list_files(vault).into_iter().filter(|f| f.kind.as_deref() == Some("loop")) {
        if let Err(e) = run(app, vault, &f.rel) {
            // Shown once, in the inbox, instead of every 30 seconds.
            crate::inbox::enqueue(app, "error", &format!("error:loop:{}", f.rel), &format!("Loop cannot run: {}", f.title.unwrap_or(f.rel.clone())), &e.to_string(), None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(created: &str, status: &str, verified: &str, card: Option<&str>) -> (String, String, String, Option<String>) {
        (created.into(), status.into(), verified.into(), card.map(str::to_string))
    }

    #[test]
    fn defaults_and_overrides() {
        let s = settings("---\ntype: loop\nboard: boards/a.md\n---\n");
        assert_eq!((s.enabled, s.auto_queue, s.max_active, s.max_per_day, s.stop_after), (true, true, 1, 5, 3));
        let s = settings("---\nenabled: false\nmax_active: 2\nmax_per_day: 0\nstop_after_failures: 1\nready: Ready\n---\n");
        assert_eq!((s.enabled, s.max_active, s.max_per_day, s.stop_after, s.ready.as_deref()), (false, 2, 0, 1, Some("Ready")));
        assert!(!s.on_pass_pr);
        let s = settings("---\non_pass: pr\ndone: Shipped\n---\n");
        assert_eq!((s.on_pass_pr, s.done.as_deref()), (true, Some("Shipped")));
    }

    #[test]
    fn counts_what_the_requests_say() {
        let mut rs = vec![
            req("2026-11-28T10:00:00+09:00", "done", "passed", Some("b.md#T1")),
            req("2026-11-29T09:00:00+09:00", "done", "failed", Some("b.md#T2")),
            req("2026-11-29T10:00:00+09:00", "todo", "", Some("b.md#T3")),
            req("2026-11-29T11:00:00+09:00", "review", "failed", None),
        ];
        let t = tally(&mut rs, "2026-11-29");
        assert_eq!((t.active, t.today, t.failed_in_a_row), (1, 3, 2));
        assert_eq!(t.carded, ["b.md#T3", "b.md#T2", "b.md#T1"]);
        // A pass in between ends the streak.
        let mut rs = vec![req("2026-11-29T09:00:00+09:00", "done", "failed", None), req("2026-11-29T10:00:00+09:00", "done", "passed", None)];
        assert_eq!(tally(&mut rs, "2026-11-29").failed_in_a_row, 0);
    }

    #[test]
    fn branch_and_done_list() {
        let card = |id: &str, title: &str| boards::Card { id: id.into(), title: title.into(), done: false, owner: None, labels: vec![], notes: vec![] };
        assert_eq!(branch_for(&card("T3", "Add a test for `vault::slug`!")), "loop/add-a-test-for-vault-slug");
        assert_eq!(branch_for(&card("T4", "テストを追加")), "loop/t4");
        let board = boards::Board {
            lists: ["Todo", "Doing", "Done"].iter().map(|n| boards::List { name: n.to_string(), cards: vec![] }).collect(),
            ..Default::default()
        };
        assert_eq!(done_list(&board, &settings("---\n---\n")).as_deref(), Some("Done"));
        assert_eq!(done_list(&board, &settings("---\ndone: doing\n---\n")).as_deref(), Some("Doing"));
        assert_eq!(done_list(&board, &settings("---\ndone: Nope\n---\n")), None);
    }

    #[test]
    fn card_becomes_prompt() {
        let c = boards::Card { id: "T3".into(), title: "Add test".into(), done: false, owner: None, labels: vec![], notes: vec!["check: cargo test".into(), "review: on".into()] };
        let p = card_prompt(&c, "boards/x.md", "Todo");
        assert!(p.starts_with("Add test\n- check: cargo test\n") && !p.contains("review: on"));
        assert_eq!(crate::session::card_of(&p).as_deref(), Some("boards/x.md#T3"));
    }
}
