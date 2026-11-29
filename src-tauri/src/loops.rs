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

use std::path::Path;

use tauri::AppHandle;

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
    fn card_becomes_prompt() {
        let c = boards::Card { id: "T3".into(), title: "Add test".into(), done: false, owner: None, labels: vec![], notes: vec!["check: cargo test".into(), "review: on".into()] };
        let p = card_prompt(&c, "boards/x.md", "Todo");
        assert!(p.starts_with("Add test\n- check: cargo test\n") && !p.contains("review: on"));
        assert_eq!(crate::session::card_of(&p).as_deref(), Some("boards/x.md#T3"));
    }
}
