//! Terminals in tabs: a login shell on a PTY, streamed to xterm.js in the webview. The PTYs, their screens and
//! what their programs report (OSC 7501) live in a `termcore::Host`; this is the app's side of it.

use std::sync::OnceLock;

use portable_pty::CommandBuilder;
use serde_json::json;
use tauri::{AppHandle, Emitter};

use crate::error::Result;
use crate::termcore::{Event, Host, Info, Snapshot, Spec};
use crate::{config, shell, vault};

#[derive(Default)]
pub struct Terminals(OnceLock<Host>);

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

impl Terminals {
    pub fn host(&self, app: &AppHandle) -> &Host {
        self.0.get_or_init(|| {
            let app = app.clone();
            Host::new(std::sync::Arc::new(move |ev| emit(&app, ev)))
        })
    }

    /// A login shell, or `command` run by one.
    pub fn open(&self, app: &AppHandle, spec: Spec) -> Result<()> {
        let cmd = build(&spec.cwd, spec.command.as_deref());
        self.host(app).open(spec, cmd)
    }

    /// A terminal started for an agent (or anything but a tab): the webview is told to show it in a new tab.
    pub fn start(&self, app: &AppHandle, cwd: &str, command: Option<&str>, title: Option<&str>) -> Result<Info> {
        let id = format!("agent-{}", &uuid_like()[..8]);
        let spec = Spec { id: id.clone(), cwd: cwd.into(), cols: 120, rows: 32, command: command.map(Into::into), title: title.map(Into::into) };
        self.open(app, spec)?;
        let info = self.host(app).info(&id)?;
        let _ = app.emit("terminal://started", json!(info));
        Ok(info)
    }

    pub fn write(&self, app: &AppHandle, id: &str, data: &str, user: bool) -> Result<()> {
        self.host(app).write(id, data, user)
    }

    pub fn resize(&self, app: &AppHandle, id: &str, cols: u16, rows: u16) -> Result<()> {
        self.host(app).resize(id, cols, rows)
    }

    pub fn close(&self, app: &AppHandle, id: &str) {
        self.host(app).close(id)
    }

    pub fn ack(&self, app: &AppHandle, id: &str) {
        self.host(app).ack(id)
    }

    pub fn snapshot(&self, app: &AppHandle, id: &str) -> Result<Snapshot> {
        self.host(app).snapshot(id)
    }

    pub fn list(&self, app: &AppHandle) -> Vec<Info> {
        self.host(app).list()
    }
}

fn uuid_like() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let n = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    format!("{:016x}", n ^ (std::process::id() as u128) << 40)
}

/// A captured terminal as Markdown: a heading and the text in a fence longer than any backtick run in it.
pub fn capture_note(title: &str, text: &str) -> String {
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest.max(2) + 1);
    format!("\n# {}\n\n{fence}text\n{}\n{fence}\n", title.trim(), text.trim_end())
}

/// The shell (or `command` run by one) for a terminal in `cwd`, with the environment a terminal has.
pub fn build(cwd: &str, command: Option<&str>) -> CommandBuilder {
    let (configured, args) = config::terminal_shell();
    let shell = configured.unwrap_or_else(shell::default_shell);
    let mut cmd = match command {
        Some(c) => command_builder(&shell, c),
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
fn command_builder(shell: &str, command: &str) -> CommandBuilder {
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
            cmd.args(["-l", "-i", "-c", command]);
            cmd
        }
        None if cfg!(unix) => {
            let mut cmd = CommandBuilder::new("/bin/sh");
            cmd.args(["-l", "-i", "-c", command]);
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
