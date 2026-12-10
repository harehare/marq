//! Terminals in tabs: a login shell on a PTY, streamed to xterm.js in the webview. The PTYs, their screens and
//! what their programs report (OSC 7501) live in a `termcore::Host`; this is the app's side of it.

#[cfg(unix)]
use std::sync::Mutex;
use std::sync::{Arc, OnceLock};

use portable_pty::CommandBuilder;
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter};

#[cfg(unix)]
use crate::error::Error;
use crate::error::Result;
use crate::termcore::{Event, Host, Info, Snapshot, Spec};
use crate::{config, shell, vault};

/// Where the terminals run: in `marq --termd`, so they outlive the app, or in the app itself.
enum Backend {
    #[cfg(unix)]
    Daemon(Mutex<Arc<crate::termd::Client>>),
    Local(Host),
}

#[derive(Default)]
pub struct Terminals(OnceLock<Backend>);

/// The events a host sends, as the webview hears them: `terminal://data`, `exit`, `status`, `title`.
fn emit(app: &AppHandle, ev: Event) {
    let name = match &ev {
        Event::Data { .. } => "terminal://data",
        Event::Exit { .. } => "terminal://exit",
        Event::Status { .. } => "terminal://status",
        Event::Title { .. } => "terminal://title",
    };
    let _ = app.emit(name, ev);
}

fn sink(app: &AppHandle) -> crate::termcore::Sink {
    let app = app.clone();
    Arc::new(move |ev| emit(&app, ev))
}

impl Terminals {
    fn backend(&self, app: &AppHandle) -> &Backend {
        self.0.get_or_init(|| {
            #[cfg(unix)]
            if config::terminal_keep_running() {
                match crate::termd::Client::connect(sink(app)) {
                    Ok(c) => return Backend::Daemon(Mutex::new(Arc::new(c))),
                    Err(e) => eprintln!("marq: terminals stay in the app: {e}"),
                }
            }
            Backend::Local(Host::new(sink(app)))
        })
    }

    /// termd's connection, made again (and termd started again) if it has gone away.
    #[cfg(unix)]
    fn client(&self, app: &AppHandle, slot: &Mutex<Arc<crate::termd::Client>>) -> Result<Arc<crate::termd::Client>> {
        let mut c = slot.lock().unwrap();
        if !c.alive() {
            *c = Arc::new(crate::termd::Client::connect(sink(app))?);
        }
        Ok(c.clone())
    }

    /// Runs `local` on the app's own host, or sends `op` to termd and reads its answer as `T`.
    #[cfg_attr(not(unix), allow(unused_variables))]
    fn run<T: DeserializeOwned>(&self, app: &AppHandle, op: Value, local: impl FnOnce(&Host) -> Result<T>) -> Result<T> {
        match self.backend(app) {
            #[cfg(unix)]
            Backend::Daemon(slot) => {
                let v = self.client(app, slot)?.call(op)?;
                serde_json::from_value(v).map_err(|e| Error::Other(e.to_string()))
            }
            Backend::Local(h) => local(h),
        }
    }

    /// Tells termd's client to report this terminal's end if termd goes away.
    fn track(&self, app: &AppHandle, id: &str, on: bool) {
        #[cfg(unix)]
        if let Backend::Daemon(slot) = self.backend(app) {
            let c = slot.lock().unwrap();
            if on { c.track(id) } else { c.forget(id) }
        }
        let _ = (app, id, on);
    }

    /// A login shell, or `command` run by one.
    pub fn open(&self, app: &AppHandle, spec: Spec) -> Result<()> {
        let id = spec.id.clone();
        self.run(app, json!({"op": "open", "spec": spec}), |h| {
            let cmd = build(&spec.cwd, spec.command.as_deref(), spec.interactive);
            h.open(spec.clone(), cmd)
        })?;
        self.track(app, &id, true);
        Ok(())
    }

    /// A terminal started for an agent (or anything but a tab): the webview is told to show it in a new tab.
    pub fn start(&self, app: &AppHandle, cwd: &str, command: Option<&str>, title: Option<&str>) -> Result<Info> {
        let id = format!("agent-{}", &uuid_like()[..12]);
        let spec = Spec { id: id.clone(), cwd: cwd.into(), cols: 120, rows: 32, command: command.map(Into::into), title: title.map(Into::into), interactive: false };
        self.open(app, spec)?;
        let info = self.info(app, &id)?;
        let _ = app.emit("terminal://started", json!(info));
        Ok(info)
    }

    pub fn write(&self, app: &AppHandle, id: &str, data: &str, user: bool) -> Result<()> {
        self.run(app, json!({"op": "write", "id": id, "data": data, "user": user}), |h| h.write(id, data, user))
    }

    pub fn resize(&self, app: &AppHandle, id: &str, cols: u16, rows: u16) -> Result<()> {
        self.run(app, json!({"op": "resize", "id": id, "cols": cols, "rows": rows}), |h| h.resize(id, cols, rows))
    }

    pub fn close(&self, app: &AppHandle, id: &str) {
        self.track(app, id, false);
        let _ = self.run(app, json!({"op": "close", "id": id}), |h| {
            h.close(id);
            Ok(())
        });
    }

    pub fn ack(&self, app: &AppHandle, id: &str) {
        let _ = self.run(app, json!({"op": "ack", "id": id}), |h| {
            h.ack(id);
            Ok(())
        });
    }

    pub fn snapshot(&self, app: &AppHandle, id: &str) -> Result<Snapshot> {
        let snap = self.run(app, json!({"op": "snapshot", "id": id}), |h| h.snapshot(id))?;
        if !snap.info.exited {
            self.track(app, id, true);
        }
        Ok(snap)
    }

    pub fn list(&self, app: &AppHandle) -> Vec<Info> {
        self.run(app, json!({"op": "list"}), |h| Ok(h.list())).unwrap_or_default()
    }

    pub fn info(&self, app: &AppHandle, id: &str) -> Result<Info> {
        self.run(app, json!({"op": "info", "id": id}), |h| h.info(id))
    }

    pub fn capture(&self, app: &AppHandle, id: &str, lines: Option<usize>, ansi: bool) -> Result<String> {
        self.run(app, json!({"op": "capture", "id": id, "lines": lines, "ansi": ansi}), |h| h.capture(id, lines, ansi))
    }

    /// The exit code once the process has ended (None inside when it is not known).
    pub fn exit(&self, app: &AppHandle, id: &str) -> Result<Option<Option<u32>>> {
        #[derive(serde::Deserialize)]
        struct Exit {
            exited: bool,
            code: Option<u32>,
        }
        self.run(app, json!({"op": "exit", "id": id}), |h| {
            let e = h.exit(id)?;
            Ok(Exit { exited: e.is_some(), code: e.flatten() })
        })
        .map(|e| e.exited.then_some(e.code))
    }
}

fn uuid_like() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let n = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    format!("{:016x}", n ^ ((std::process::id() as u128) << 40))
}

/// A captured terminal as Markdown: a heading and the text in a fence longer than any backtick run in it.
pub fn capture_note(title: &str, text: &str) -> String {
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest.max(2) + 1);
    format!("\n# {}\n\n{fence}text\n{}\n{fence}\n", title.trim(), text.trim_end())
}

/// The shell (or `command` run by one) for a terminal in `cwd`, with the environment a terminal has.
/// `interactive` false runs `command` without the shell's interactive startup (zsh's .zshrc and the like), which
/// may start a multiplexer or ask questions: for commands agents run.
pub fn build(cwd: &str, command: Option<&str>, interactive: bool) -> CommandBuilder {
    let (configured, args) = config::terminal_shell();
    let shell = configured.unwrap_or_else(shell::default_shell);
    let mut cmd = match command {
        Some(c) => command_builder(&shell, c, interactive),
        None => {
            let mut cmd = CommandBuilder::new(&shell);
            // A login shell on Unix; PowerShell and cmd have no such thing.
            cmd.args(args.unwrap_or_else(|| if cfg!(unix) { vec!["-l".into()] } else { vec![] }));
            cmd
        }
    };
    cmd.cwd(vault::expand_home(cwd));
    cmd.env("PATH", shell::path());
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    if let Some(lang) = shell::lang() {
        cmd.env("LANG", lang);
    }
    cmd
}

/// `command` run by `shell`. Commands are written for sh, which nu, fish and the like don't parse, so those
/// run it through an sh-style shell instead. PowerShell and cmd run it in their own syntax.
fn command_builder(shell: &str, command: &str, interactive: bool) -> CommandBuilder {
    let flags: &[&str] = if interactive { &["-l", "-i", "-c"] } else { &["-l", "-c"] };
    if let Some(args) = shell::command_args(shell, command) {
        let mut cmd = CommandBuilder::new(shell);
        cmd.args(args);
        return cmd;
    }
    let sh = [Some(shell.to_string()), std::env::var("SHELL").ok(), Some(shell::default_shell())]
        .into_iter()
        .flatten()
        .find(|s| posix(s) && std::path::Path::new(s).exists());
    match sh {
        Some(sh) => {
            let mut cmd = CommandBuilder::new(sh);
            cmd.args(flags);
            cmd.arg(command);
            cmd
        }
        None if cfg!(unix) => {
            let mut cmd = CommandBuilder::new("/bin/sh");
            cmd.args(flags);
            cmd.arg(command);
            cmd
        }
        // Windows without an sh-style shell: the default shell, in its own syntax.
        None => {
            let default = shell::default_shell();
            let mut cmd = CommandBuilder::new(&default);
            cmd.args(shell::command_args(&default, command).unwrap_or_else(|| vec!["/C".into(), command.into()]));
            cmd
        }
    }
}

/// Whether the shell runs sh syntax.
fn posix(shell: &str) -> bool {
    matches!(shell::shell_name(shell).as_str(), "sh" | "bash" | "zsh" | "dash" | "ksh")
}

#[cfg(test)]
mod tests {
    #[test]
    fn fences_a_capture_past_its_backticks() {
        assert_eq!(super::capture_note("t", "a ``` b"), "\n# t\n\n````text\na ``` b\n````\n");
        assert!(super::capture_note("t", "x").contains("```text\nx\n```"));
    }

    #[test]
    fn tells_posix_shells() {
        assert!(super::posix("/bin/zsh") && super::posix("/opt/homebrew/bin/bash") && super::posix("sh"));
        assert!(!super::posix("/opt/homebrew/bin/nu") && !super::posix("/opt/homebrew/bin/fish"));
        assert!(super::posix(r"C:\Program Files\Git\bin\bash.exe") && !super::posix("pwsh.exe"));
    }
}
