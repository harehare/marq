//! Child sessions: a session starts another one for part of its work and, if it wants, waits for
//! the result.
//!
//! The child is an ordinary request note (`spawned_by: <parent id>`) run in its own worktree, so it
//! shows up in the session list, the Inbox and the Changes panel like any other task. The parent
//! either waits (like `term_run`: it polls until the child's turn ends or the timeout passes) or is
//! sent the answer later through the same reply path as `send_to_session`.
//!
//! Limits keep a runaway agent cheap: a child cannot start children, a session has at most
//! `MAX_RUNNING` children at work and `MAX_TOTAL` over its life (counted until Marq restarts).

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, Manager};

use crate::error::{Error, Result};
use crate::session::{self, SessionMeta};
use crate::sidecar::Runner;
use crate::{NewTask, RunOptions, relay, vault};

const MAX_RUNNING: usize = 3;
const MAX_TOTAL: usize = 10;
const DEFAULT_WAIT_SECS: u64 = 600;
const MAX_WAIT_SECS: u64 = 600;

/// Parent session -> the children it started.
fn children() -> &'static Mutex<HashMap<String, Vec<String>>> {
    static CHILDREN: OnceLock<Mutex<HashMap<String, Vec<String>>>> = OnceLock::new();
    CHILDREN.get_or_init(Default::default)
}

/// Whether `meta` is a child: its request note says who started it.
fn is_child(vault: &Path, meta: &SessionMeta) -> bool {
    session::find_origin(vault, meta)
        .and_then(|p| crate::vault::read_text(p).ok())
        .is_some_and(|t| vault::fm_get(&t, "spawned_by").is_some())
}

/// Refuses when `parent` may not start another child.
fn check_limits(app: &AppHandle, vault: &Path, parent: &SessionMeta) -> Result<()> {
    if is_child(vault, parent) {
        return Err(Error::Other("a session started by another session cannot start sessions of its own".into()));
    }
    let runner = app.state::<Runner>();
    let all = children().lock().unwrap();
    let mine = all.get(&parent.id).map(Vec::as_slice).unwrap_or_default();
    if mine.len() >= MAX_TOTAL {
        return Err(Error::Other(format!("this session has already started {MAX_TOTAL} sessions; ask the user to start more")));
    }
    if mine.iter().filter(|c| runner.is_busy(c)).count() >= MAX_RUNNING {
        return Err(Error::Other(format!("{MAX_RUNNING} sessions started by this one are still working; wait for one to finish")));
    }
    Ok(())
}

fn title_of(prompt: &str) -> String {
    let first = prompt.lines().map(|l| l.trim_start_matches(['#', '-', '*', ' '])).find(|l| !l.is_empty()).unwrap_or("Sub-task");
    first.chars().take(60).collect()
}

/// Starts a session on `prompt` for `parent`. With `wait` (the default) it returns the child's
/// result, or, when `timeout_secs` passes first, says the child is still working; the answer is
/// then sent to the parent as a message when the child finishes its turn.
pub fn spawn(app: &AppHandle, vault: &Path, parent: &str, p: &Value) -> Result<Value> {
    let text = |k: &str| p[k].as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    let prompt = text("prompt").ok_or_else(|| Error::Other("prompt is required".into()))?;
    let meta = session::meta(vault, parent)?;
    check_limits(app, vault, &meta)?;

    let task = NewTask {
        title: text("title").unwrap_or_else(|| title_of(&prompt)),
        prompt,
        project: text("project").unwrap_or_else(|| meta.project().to_string()),
        permission_mode: meta.permission_mode.clone(),
        model: text("model"),
        effort: text("effort"),
        worktree: p["worktree"].as_bool().unwrap_or(true),
        extra: vec![("spawned_by".into(), parent.into())],
        ..Default::default()
    };
    let v = vault.to_string_lossy().into_owned();
    let rel = crate::write_request(&v, task)?;
    let started = crate::start_from_note(app.clone(), &v, &rel, 0, RunOptions::default())?;
    let child = started.session_id;
    children().lock().unwrap().entry(parent.to_string()).or_default().push(child.clone());
    let _ = app.emit("sessions://changed", &child);

    let wait = p["wait"].as_bool().unwrap_or(true);
    // Both sessions show a link to the other from the start. A parent that waits is not sent a
    // reply unless it gives up waiting.
    link(app, vault, parent, &child, !wait, true)?;
    if wait {
        let secs = p["timeout_secs"].as_u64().unwrap_or(DEFAULT_WAIT_SECS).clamp(1, MAX_WAIT_SECS);
        let until = Instant::now() + Duration::from_secs(secs);
        loop {
            let events = session::read_events(vault, &child)?;
            if session::status_of(&events) != "running" {
                return outcome(vault, &child, &events);
            }
            if Instant::now() >= until {
                break;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        link(app, vault, parent, &child, true, false)?;
    }
    Ok(json!({"session_id": child, "status": "running",
        "note": "It is still working. Its answer will arrive as a new message when it finishes; do not wait or poll for it. read_session shows where it is."}))
}

/// How a finished child ended: its status, last reply and where its work is.
fn outcome(vault: &Path, child: &str, events: &[Value]) -> Result<Value> {
    let meta = session::meta(vault, child)?;
    Ok(json!({
        "session_id": child,
        "status": session::status_of(events),
        "result": session::last_result(events),
        "branch": meta.worktree.as_ref().map(|w| &w.branch),
        "path": meta.worktree.as_ref().map(|w| &w.path),
    }))
}

/// Logs the link between the two sessions so each can open the other. With `reply` the child's
/// first answer is also sent to the parent when it is done (or now, if it already is). `rows` false
/// writes only that request, for a child whose link rows are already shown.
fn link(app: &AppHandle, vault: &Path, parent: &str, child: &str, reply: bool, rows: bool) -> Result<()> {
    let sender = session::meta(vault, parent)?;
    let meta = session::meta(vault, child)?;
    let (id, at) = (vault::new_id(), vault::now());
    let message = json!({"type": "marq_message", "id": id, "from": parent, "title": sender.title, "reply": reply, "first": reply, "quiet": !rows, "by": "session", "at": at});
    let sent = json!({"type": "marq_sent", "id": id, "to": child, "title": meta.title, "reply": reply, "by": "session", "at": at});
    let lines = if rows { vec![(child, message), (parent, sent)] } else { vec![(child, message)] };
    for (session, line) in lines {
        session::append(&session::raw_path(vault, session), &line)?;
        let _ = app.emit("session://event", json!({"session_id": session, "event": line}));
    }
    if reply {
        // The child may have finished while this was written; the reply is delivered once either way.
        relay::on_turn_end(app, vault, child)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_come_from_the_first_line() {
        assert_eq!(title_of("\n## Fix the login\n\nDetails"), "Fix the login");
        assert_eq!(title_of("   "), "Sub-task");
        assert_eq!(title_of(&"x".repeat(100)).chars().count(), 60);
    }
}
