//! Terminals without the window: each PTY, its screen (vt100, with scrollback) and what its programs report
//! about themselves (OSC 7501). The app runs a `Host` itself, or reaches one in `marq --termd` (see `termd`),
//! which keeps the shells running after the app quits.

use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Write};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine;
use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// Lines of history kept per terminal, for capture and for redrawing a terminal that is shown again.
const SCROLLBACK: usize = 10_000;

// ---------------------------------------------------------------------------------------------------------
// Program status: OSC 7501 (https://www.superlogical.com/rex/docs/build/program-status, revision 0.4).

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Idle,
    Working,
    Done,
    Blocked,
    Error,
}

impl State {
    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "idle" => Self::Idle,
            "working" => Self::Working,
            "done" => Self::Done,
            "blocked" => Self::Blocked,
            "error" => Self::Error,
            _ => return None,
        })
    }

    /// How much it asks for the user's attention; the tab shows the highest.
    fn urgency(self) -> u8 {
        match self {
            Self::Idle => 0,
            Self::Done => 1,
            Self::Working => 2,
            Self::Error => 3,
            Self::Blocked => 4,
        }
    }

    /// Ends with the process, or when the shell shows its prompt again.
    fn transient(self) -> bool {
        matches!(self, Self::Working | Self::Blocked)
    }
}

/// One program's (or one of its parts') report. `id` is empty for the terminal's own record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Record {
    pub id: String,
    pub state: State,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub msg: Option<String>,
    #[serde(skip)]
    seq: u64,
}

const MAX_SEQUENCE: usize = 4096;
const MAX_RECORDS: usize = 256;
pub const QUERY_REPLY: &str = "\x1b]7501;?:states=idle,working,done,blocked,error:kinds=permission,question,auth\x1b\\";

/// What a report asked for.
#[derive(Debug, PartialEq)]
pub enum Report {
    /// `?`: answer with `QUERY_REPLY`.
    Query,
    Set(Record),
    Clear(String),
}

fn valid_segment(s: &str) -> bool {
    (1..=32).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.+-".contains(&b))
}

fn decode_text(v: &str, max_encoded: usize, max_decoded: usize) -> Option<String> {
    if v.len() > max_encoded {
        return None;
    }
    let engine = base64::engine::GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        base64::engine::GeneralPurposeConfig::new().with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent),
    );
    let text = String::from_utf8(engine.decode(v).ok()?).ok()?;
    (text.len() <= max_decoded && !text.chars().any(char::is_control)).then_some(text)
}

/// Reads the part after `7501;`. None when the report is to be ignored.
pub fn parse_report(body: &str) -> Option<Report> {
    if body.len() > MAX_SEQUENCE {
        return None;
    }
    if body.trim() == "?" {
        return Some(Report::Query);
    }
    let mut pairs: HashMap<&str, &str> = HashMap::new();
    for pair in body.split(':') {
        let Some((k, v)) = pair.split_once('=') else { continue };
        let (k, v) = (k.trim(), v.trim());
        if k.is_empty() || k.len() > 16 || !k.bytes().all(|b| b.is_ascii_lowercase()) {
            continue;
        }
        if !v.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.,+/=-".contains(&b)) {
            continue;
        }
        pairs.insert(k, v);
    }
    let id = pairs.get("id").copied().unwrap_or("");
    if !id.is_empty() && (id.len() > 128 || id.split('/').count() > 8 || !id.split('/').all(valid_segment)) {
        return None;
    }
    let state = pairs.get("state").copied()?;
    if state == "clear" {
        return Some(Report::Clear(id.into()));
    }
    let state = State::parse(state)?;
    let text = |k: &str, enc: usize, dec: usize| -> Option<Option<String>> {
        match pairs.get(k) {
            None => Some(None),
            Some(v) => decode_text(v, enc, dec).map(Some),
        }
    };
    let msg = text("msg", 2732, 2048)?;
    let title = text("title", 256, 192)?;
    let kind = pairs.get("kind").filter(|k| state == State::Blocked && matches!(**k, "permission" | "question" | "auth")).map(|k| k.to_string());
    let progress = pairs
        .get("progress")
        .filter(|_| state.transient())
        .and_then(|p| p.parse::<u8>().ok())
        .filter(|p| *p <= 100);
    let app = pairs.get("app").filter(|a| valid_segment(a)).map(|a| a.to_string());
    Some(Report::Set(Record { id: id.into(), state, kind, progress, app, title, msg, seq: 0 }))
}

/// A terminal's records, by id.
#[derive(Debug, Default)]
pub struct Records {
    map: BTreeMap<String, Record>,
    seq: u64,
}

fn within(id: &str, parent: &str) -> bool {
    parent.is_empty() || id == parent || id.strip_prefix(parent).is_some_and(|r| r.starts_with('/'))
}

impl Records {
    /// Applies a report; true when the records changed.
    pub fn apply(&mut self, report: Report) -> bool {
        match report {
            Report::Query => false,
            Report::Clear(id) => {
                let before = self.map.len();
                self.map.retain(|k, _| !within(k, &id));
                before != self.map.len()
            }
            Report::Set(mut r) => {
                self.seq += 1;
                r.seq = self.seq;
                self.map.insert(r.id.clone(), r);
                while self.map.len() > MAX_RECORDS {
                    if let Some(oldest) = self.map.values().min_by_key(|r| r.seq).map(|r| r.id.clone()) {
                        self.map.remove(&oldest);
                    }
                }
                true
            }
        }
    }

    fn drop_where(&mut self, f: impl Fn(&Record) -> bool) -> bool {
        let before = self.map.len();
        self.map.retain(|_, r| !f(r));
        before != self.map.len()
    }

    /// The process ended, or the shell is back at its prompt: nothing is working or waiting any more.
    pub fn end_transient(&mut self) -> bool {
        self.drop_where(|r| r.state.transient())
    }

    /// The user is back: finished and failed reports have been seen.
    pub fn ack(&mut self) -> bool {
        self.drop_where(|r| matches!(r.state, State::Done | State::Error))
    }

    /// The record to show for the terminal: the most urgent, the latest among equals, with `app` inherited.
    pub fn top(&self) -> Option<Record> {
        let mut r = self.map.values().max_by_key(|r| (r.state.urgency(), r.seq))?.clone();
        if r.app.is_none() {
            let mut id = r.id.as_str();
            while let Some((parent, _)) = id.rsplit_once('/') {
                id = parent;
                if let Some(app) = self.map.get(id).and_then(|p| p.app.clone()) {
                    r.app = Some(app);
                    break;
                }
            }
            if r.app.is_none() && !r.id.is_empty() {
                r.app = self.map.get("").and_then(|p| p.app.clone());
            }
        }
        Some(r)
    }

    pub fn all(&self) -> Vec<Record> {
        self.map.values().cloned().collect()
    }
}

// ---------------------------------------------------------------------------------------------------------
// The screen, and what the parser passes on.

#[derive(Default)]
struct Callbacks {
    records: Records,
    /// Records changed since the last look.
    dirty: bool,
    /// A program asked which states this terminal knows.
    query: bool,
    title: String,
}

impl vt100::Callbacks for Callbacks {
    fn set_window_title(&mut self, _: &mut vt100::Screen, title: &[u8]) {
        self.title = String::from_utf8_lossy(title).into_owned();
    }

    fn unhandled_osc(&mut self, _: &mut vt100::Screen, params: &[&[u8]]) {
        match params {
            [b"7501", rest @ ..] => {
                let body = rest.iter().map(|p| String::from_utf8_lossy(p)).collect::<Vec<_>>().join(";");
                match parse_report(&body) {
                    Some(Report::Query) => self.query = true,
                    Some(r) => self.dirty |= self.records.apply(r),
                    None => {}
                }
            }
            // A new prompt (shell integration): what was running has finished.
            [b"133", kind, ..] if kind.starts_with(b"A") => self.dirty |= self.records.end_transient(),
            _ => {}
        }
    }
}

type Screen = vt100::Parser<Callbacks>;

fn size(rows: u16, cols: u16) -> (std::num::NonZeroU16, std::num::NonZeroU16) {
    let nz = |v: u16, d: u16| std::num::NonZeroU16::new(v).unwrap_or(std::num::NonZeroU16::new(d).unwrap());
    (nz(rows, 24), nz(cols, 80))
}

/// Every line of the screen and its history, oldest first, plain or with colours.
fn all_rows(vt: &mut Screen, formatted: bool) -> Vec<String> {
    let screen = vt.screen_mut();
    let cols = screen.size().1.get();
    let rows = screen.size().0.get() as usize;
    screen.set_scrollback(usize::MAX);
    let mut k = screen.scrollback();
    let mut out = vec![];
    let row_strings = |s: &vt100::Screen| -> Vec<String> {
        if formatted {
            s.rows_formatted(0, cols).collect()
        } else {
            s.rows(0, cols).collect()
        }
    };
    loop {
        screen.set_scrollback(k);
        let visible = row_strings(screen);
        if k == 0 {
            out.extend(visible);
            break;
        }
        let take = k.min(rows);
        out.extend(visible.into_iter().take(take));
        k -= take;
    }
    screen.set_scrollback(0);
    out
}

// ---------------------------------------------------------------------------------------------------------
// The host.

/// What a host says about its terminals. Data carries a running count, so a view that attaches mid-stream
/// can skip what its snapshot already showed.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "ev", rename_all = "lowercase")]
pub enum Event {
    Data { id: String, seq: u64, data: String },
    Exit { id: String, code: Option<u32> },
    Status { id: String, status: Option<Record>, records: Vec<Record> },
    Title { id: String, title: String },
}

pub type Sink = Arc<dyn Fn(Event) + Send + Sync>;

/// How to start a terminal.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Spec {
    pub id: String,
    pub cwd: String,
    pub cols: u16,
    pub rows: u16,
    #[serde(default)]
    pub command: Option<String>,
    /// A name to show; agents give one.
    #[serde(default)]
    pub title: Option<String>,
    /// Whether `command` runs in an interactive shell (with its startup files), as a terminal the user opened does.
    #[serde(default = "yes")]
    pub interactive: bool,
}

fn yes() -> bool {
    true
}

/// A terminal as listed.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Info {
    pub id: String,
    pub cwd: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    pub title: String,
    /// When it started, ms since the epoch.
    pub started: u64,
    /// The exit code once the process has ended (`Some(None)`-like: `exited` true and no code when unknown).
    pub exited: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<Record>,
}

/// A view of a terminal to start drawing from: the screen as it is, and the count of the data it includes.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Snapshot {
    pub seq: u64,
    pub data: String,
    pub info: Info,
}

struct Term {
    spec: Spec,
    started: u64,
    master: Mutex<Box<dyn MasterPty + Send>>,
    writer: Mutex<Box<dyn Write + Send>>,
    child: Mutex<Box<dyn Child + Send + Sync>>,
    /// The screen and the count of data fed to it, under one lock so a snapshot and its count agree.
    vt: Mutex<(Screen, u64)>,
    exit: Mutex<Option<Option<u32>>>,
}

impl Term {
    fn info(&self) -> Info {
        let vt = self.vt.lock().unwrap();
        let cb = vt.0.callbacks();
        let exit = *self.exit.lock().unwrap();
        Info {
            id: self.spec.id.clone(),
            cwd: self.spec.cwd.clone(),
            command: self.spec.command.clone(),
            title: self.spec.title.clone().filter(|t| !t.is_empty()).unwrap_or_else(|| cb.title.clone()),
            started: self.started,
            exited: exit.is_some(),
            code: exit.flatten(),
            status: cb.records.top(),
        }
    }
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// The terminals of one process, and where their events go.
pub struct Host {
    terms: Mutex<HashMap<String, Arc<Term>>>,
    sink: Sink,
}

impl Host {
    pub fn new(sink: Sink) -> Self {
        Self { terms: Mutex::new(HashMap::new()), sink }
    }

    fn get(&self, id: &str) -> Result<Arc<Term>> {
        self.terms.lock().unwrap().get(id).cloned().ok_or_else(|| Error::Other(format!("no terminal {id}")))
    }

    pub fn has(&self, id: &str) -> bool {
        self.terms.lock().unwrap().contains_key(id)
    }

    /// Starts `cmd` on a new PTY as terminal `spec.id`.
    pub fn open(&self, spec: Spec, cmd: CommandBuilder) -> Result<()> {
        if self.has(&spec.id) {
            return Err(Error::Other(format!("terminal {} is already open", spec.id)));
        }
        let (rows, cols) = size(spec.rows, spec.cols);
        let pty = native_pty_system()
            .openpty(PtySize { rows: rows.get(), cols: cols.get(), pixel_width: 0, pixel_height: 0 })
            .map_err(|e| Error::Other(format!("could not open a terminal: {e}")))?;
        let child = pty.slave.spawn_command(cmd).map_err(|e| Error::Other(format!("could not start the shell: {e}")))?;
        drop(pty.slave);
        let mut reader = pty.master.try_clone_reader().map_err(|e| Error::Other(e.to_string()))?;
        let writer = pty.master.take_writer().map_err(|e| Error::Other(e.to_string()))?;
        let term = Arc::new(Term {
            started: now_ms(),
            master: Mutex::new(pty.master),
            writer: Mutex::new(writer),
            child: Mutex::new(child),
            vt: Mutex::new((vt100::Parser::new_with_callbacks(rows, cols, SCROLLBACK, Callbacks::default()), 0)),
            exit: Mutex::new(None),
            spec,
        });
        self.terms.lock().unwrap().insert(term.spec.id.clone(), term.clone());

        // Output goes out from its own thread: while one event is being sent, what the shell writes meanwhile
        // piles up and goes in the next, so heavy output means fewer, larger events. Nothing waits for more,
        // so a keystroke's echo is not delayed.
        enum Out {
            Data(u64, String),
            Status,
            Title(String),
        }
        let (tx, rx) = std::sync::mpsc::channel::<Out>();
        let (sink, t) = (self.sink.clone(), term.clone());
        std::thread::spawn(move || {
            let id = t.spec.id.clone();
            let status = |t: &Term| {
                let vt = t.vt.lock().unwrap();
                let r = &vt.0.callbacks().records;
                Event::Status { id: t.spec.id.clone(), status: r.top(), records: r.all() }
            };
            while let Ok(first) = rx.recv() {
                let mut pending = Some(first);
                // Runs of data are joined; a status or title in between goes out in its place.
                let mut data: Option<(u64, String)> = None;
                while let Some(out) = pending.take() {
                    match out {
                        Out::Data(seq, d) => match &mut data {
                            Some((s, buf)) if buf.len() < 512 * 1024 => {
                                *s = seq;
                                buf.push_str(&d);
                            }
                            _ => {
                                if let Some((seq, data)) = data.take() {
                                    sink(Event::Data { id: id.clone(), seq, data });
                                }
                                data = Some((seq, d));
                            }
                        },
                        other => {
                            if let Some((seq, data)) = data.take() {
                                sink(Event::Data { id: id.clone(), seq, data });
                            }
                            match other {
                                Out::Status => sink(status(&t)),
                                Out::Title(title) => sink(Event::Title { id: id.clone(), title }),
                                Out::Data(..) => unreachable!(),
                            }
                        }
                    }
                    pending = rx.try_recv().ok();
                }
                if let Some((seq, data)) = data.take() {
                    sink(Event::Data { id: id.clone(), seq, data });
                }
            }
            // The reader has ended: the process is gone.
            let code = t.child.lock().unwrap().wait().ok().map(|s| s.exit_code());
            *t.exit.lock().unwrap() = Some(code);
            let changed = t.vt.lock().unwrap().0.callbacks_mut().records.end_transient();
            if changed {
                sink(status(&t));
            }
            sink(Event::Exit { id, code });
        });
        let t = term;
        std::thread::spawn(move || {
            let mut buf = [0u8; 8192];
            // Bytes of a UTF-8 character split across reads.
            let mut rest: Vec<u8> = vec![];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 {
                    break;
                }
                rest.extend_from_slice(&buf[..n]);
                let valid = match std::str::from_utf8(&rest) {
                    Ok(_) => rest.len(),
                    Err(e) if e.error_len().is_none() => e.valid_up_to(),
                    Err(_) => rest.len(),
                };
                let data = String::from_utf8_lossy(&rest[..valid]).into_owned();
                rest.drain(..valid);
                if data.is_empty() {
                    continue;
                }
                let (seq, dirty, query, title) = {
                    let mut vt = t.vt.lock().unwrap();
                    let before = vt.0.callbacks().title.clone();
                    vt.0.process(data.as_bytes());
                    vt.1 += 1;
                    let cb = vt.0.callbacks_mut();
                    let (dirty, query) = (std::mem::take(&mut cb.dirty), std::mem::take(&mut cb.query));
                    let title = (cb.title != before).then(|| cb.title.clone());
                    (vt.1, dirty, query, title)
                };
                if query {
                    let _ = t.writer.lock().unwrap().write_all(QUERY_REPLY.as_bytes());
                }
                if tx.send(Out::Data(seq, data)).is_err() {
                    break;
                }
                if dirty {
                    let _ = tx.send(Out::Status);
                }
                if let Some(title) = title {
                    let _ = tx.send(Out::Title(title));
                }
            }
        });
        Ok(())
    }

    /// Input for the terminal. `user` marks keys the user typed: they acknowledge finished and failed reports.
    pub fn write(&self, id: &str, data: &str, user: bool) -> Result<()> {
        let t = self.get(id)?;
        t.writer.lock().unwrap().write_all(data.as_bytes())?;
        if user {
            self.ack(id);
        }
        Ok(())
    }

    /// The user has seen what finished or failed.
    pub fn ack(&self, id: &str) {
        let Ok(t) = self.get(id) else { return };
        let ev = {
            let mut vt = t.vt.lock().unwrap();
            let r = &mut vt.0.callbacks_mut().records;
            r.ack().then(|| Event::Status { id: id.into(), status: r.top(), records: r.all() })
        };
        if let Some(e) = ev {
            (self.sink)(e)
        }
    }

    pub fn resize(&self, id: &str, cols: u16, rows: u16) -> Result<()> {
        let t = self.get(id)?;
        let (r, c) = size(rows, cols);
        t.master
            .lock()
            .unwrap()
            .resize(PtySize { rows: r.get(), cols: c.get(), pixel_width: 0, pixel_height: 0 })
            .map_err(|e| Error::Other(e.to_string()))?;
        t.vt.lock().unwrap().0.screen_mut().set_size(r, c);
        Ok(())
    }

    /// Ends the process and forgets the terminal.
    pub fn close(&self, id: &str) {
        if let Some(t) = self.terms.lock().unwrap().remove(id) {
            let _ = t.child.lock().unwrap().kill();
        }
    }

    pub fn list(&self) -> Vec<Info> {
        let terms: Vec<_> = self.terms.lock().unwrap().values().cloned().collect();
        let mut list: Vec<Info> = terms.iter().map(|t| t.info()).collect();
        list.sort_by_key(|i| i.started);
        list
    }

    pub fn info(&self, id: &str) -> Result<Info> {
        Ok(self.get(id)?.info())
    }

    /// The last `lines` lines of the screen and its history (all when None), plain or with colours.
    pub fn capture(&self, id: &str, lines: Option<usize>, ansi: bool) -> Result<String> {
        let t = self.get(id)?;
        let mut rows = all_rows(&mut t.vt.lock().unwrap().0, ansi);
        let blank = |r: &String| if ansi { strip_ansi(r).trim().is_empty() } else { r.trim().is_empty() };
        while rows.last().is_some_and(blank) {
            rows.pop();
        }
        let from = lines.map_or(0, |n| rows.len().saturating_sub(n));
        let rows: Vec<String> = rows[from..].iter().map(|r| r.trim_end().to_string()).collect();
        Ok(rows.join(if ansi { "\x1b[m\r\n" } else { "\n" }))
    }

    /// What a view needs to start drawing the terminal: its history and screen as escape codes, and the count
    /// of the data they include (later data events with a count up to it are already drawn).
    pub fn snapshot(&self, id: &str) -> Result<Snapshot> {
        let t = self.get(id)?;
        let info = t.info();
        let mut vt = t.vt.lock().unwrap();
        let seq = vt.1;
        let screen_rows = vt.0.screen().size().0.get() as usize;
        let rows = all_rows(&mut vt.0, true);
        let history = rows.len().saturating_sub(screen_rows);
        let mut data = String::new();
        // The history is printed and pushed off the top by blank lines; the screen is then drawn over it.
        for r in &rows[..history] {
            data.push_str(r);
            data.push_str("\x1b[m\r\n");
        }
        if history > 0 {
            data.push_str(&"\r\n".repeat(screen_rows));
        }
        data.push_str(&vt.0.screen().state_formatted());
        Ok(Snapshot { seq, data, info })
    }

    /// The exit code, once the process has ended.
    pub fn exit(&self, id: &str) -> Result<Option<Option<u32>>> {
        Ok(*self.get(id)?.exit.lock().unwrap())
    }
}

/// The bytes a named key sends: `enter`, `tab`, `escape`, `backspace`, `up` / `down` / `left` / `right`,
/// `home`, `end`, `pageup`, `pagedown`, `delete`, `space`, or `ctrl-<letter>` (`ctrl-c`). None for others.
pub fn key_bytes(name: &str) -> Option<String> {
    let n = name.trim().to_ascii_lowercase().replace(['+', '_'], "-");
    Some(match n.as_str() {
        "enter" | "return" => "\r".into(),
        "tab" => "\t".into(),
        "escape" | "esc" => "\x1b".into(),
        "backspace" => "\x7f".into(),
        "space" => " ".into(),
        "up" => "\x1b[A".into(),
        "down" => "\x1b[B".into(),
        "right" => "\x1b[C".into(),
        "left" => "\x1b[D".into(),
        "home" => "\x1b[H".into(),
        "end" => "\x1b[F".into(),
        "pageup" => "\x1b[5~".into(),
        "pagedown" => "\x1b[6~".into(),
        "delete" => "\x1b[3~".into(),
        _ => {
            let c = n.strip_prefix("ctrl-").or_else(|| n.strip_prefix("c-"))?;
            let b = c.bytes().next().filter(|b| c.len() == 1 && b.is_ascii_lowercase())?;
            ((b - b'a' + 1) as char).to_string()
        }
    })
}

/// Text without its escape codes.
pub fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('[') => {
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            Some(']') => {
                while let Some(c) = chars.next() {
                    if c == '\x07' || (c == '\x1b' && chars.next_if_eq(&'\\').is_some()) {
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(body: &str) -> Record {
        match parse_report(body) {
            Some(Report::Set(r)) => r,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn reads_reports_from_the_spec() {
        let r = set("state=blocked:kind=permission:app=terraform:msg=QXBwbHkgMyB0byBhZGQsIDEgdG8gY2hhbmdlLCAwIHRvIGRlc3Ryb3k/");
        assert_eq!((r.state, r.kind.as_deref(), r.app.as_deref()), (State::Blocked, Some("permission"), Some("terraform")));
        assert_eq!(r.msg.as_deref(), Some("Apply 3 to add, 1 to change, 0 to destroy?"));
        let r = set(" state=working : id=us-east : title=VVMgRWFzdA== : progress=40 : msg=UHVzaGluZyBpbWFnZQ ");
        assert_eq!((r.id.as_str(), r.title.as_deref(), r.progress, r.msg.as_deref()), ("us-east", Some("US East"), Some(40), Some("Pushing image")));
        assert_eq!(parse_report("?"), Some(Report::Query));
        assert_eq!(parse_report("state=clear:id=eu-west"), Some(Report::Clear("eu-west".into())));
    }

    #[test]
    fn ignores_what_the_spec_says_to_ignore() {
        assert_eq!(parse_report("state=sleeping"), None);
        assert_eq!(parse_report("app=x"), None);
        assert_eq!(parse_report("state=idle:id=a//b"), None);
        // A newline in the text throws the whole report away.
        assert_eq!(parse_report("state=done:msg=YQpi"), None);
        // Bad pairs are skipped, unknown keys ignored, kind only with blocked, progress only while working.
        let r = set("state=done:kind=permission:progress=50:junk:foo=bar");
        assert_eq!((r.kind, r.progress), (None, None));
        assert_eq!(set("state=working:progress=101").progress, None);
    }

    #[test]
    fn shows_the_most_urgent_and_drops_what_ends() {
        let mut rs = Records::default();
        rs.apply(parse_report("state=idle:app=claude-code").unwrap());
        rs.apply(parse_report("state=working:id=build").unwrap());
        rs.apply(parse_report("state=blocked:id=build/test:kind=question").unwrap());
        let top = rs.top().unwrap();
        assert_eq!((top.state, top.id.as_str(), top.app.as_deref()), (State::Blocked, "build/test", Some("claude-code")));
        assert!(rs.apply(Report::Clear("build".into())));
        assert_eq!(rs.top().unwrap().state, State::Idle);
        rs.apply(parse_report("state=working").unwrap());
        rs.apply(parse_report("state=done:id=x").unwrap());
        assert!(rs.end_transient());
        assert_eq!(rs.top().unwrap().state, State::Done);
        assert!(rs.ack());
        assert!(rs.top().is_none());
    }

    #[test]
    fn the_screen_passes_reports_on() {
        let mut vt: Screen = vt100::Parser::new_with_callbacks(size(5, 40).0, size(5, 40).1, 100, Callbacks::default());
        vt.process(b"hi\x1b]7501;state=working:app=brew:msg=SW5zdGFsbGluZyB1cGRhdGVz\x1b\\there\x1b]0;title\x07");
        let cb = vt.callbacks_mut();
        assert!(std::mem::take(&mut cb.dirty));
        assert_eq!(cb.records.top().unwrap().msg.as_deref(), Some("Installing updates"));
        assert_eq!(cb.title, "title");
        vt.process(b"\x1b]7501;?\x07");
        assert!(vt.callbacks().query);
        vt.process(b"\x1b]133;A\x07");
        assert!(vt.callbacks().records.top().is_none());
        assert_eq!(vt.screen().contents().trim(), "hithere");
    }

    #[test]
    fn reads_the_history_in_order() {
        let mut vt: Screen = vt100::Parser::new_with_callbacks(size(3, 20).0, size(3, 20).1, 100, Callbacks::default());
        for i in 1..=8 {
            vt.process(format!("line {i}\r\n").as_bytes());
        }
        let rows = all_rows(&mut vt, false);
        let text: Vec<&str> = rows.iter().map(|r| r.trim()).filter(|r| !r.is_empty()).collect();
        assert_eq!(text, (1..=8).map(|i| format!("line {i}")).collect::<Vec<_>>());
        assert_eq!(vt.screen().scrollback(), 0);
    }

    #[test]
    fn names_keys() {
        assert_eq!(key_bytes("Enter").as_deref(), Some("\r"));
        assert_eq!(key_bytes("ctrl-c").as_deref(), Some("\x03"));
        assert_eq!(key_bytes("C+d").as_deref(), Some("\x04"));
        assert_eq!(key_bytes("up").as_deref(), Some("\x1b[A"));
        assert_eq!(key_bytes("hyper"), None);
    }

    #[test]
    fn strips_escape_codes() {
        assert_eq!(strip_ansi("\x1b[1;31mred\x1b[m \x1b]0;t\x07ok\x1b]8;;u\x1b\\"), "red ok");
    }

    #[cfg(unix)]
    #[test]
    fn a_host_runs_a_program_and_reports_it() {
        let events: Arc<Mutex<Vec<Event>>> = Arc::default();
        let seen = events.clone();
        let host = Host::new(Arc::new(move |e| seen.lock().unwrap().push(e)));
        let mut cmd = CommandBuilder::new("/bin/sh");
        cmd.args(["-c", r"printf 'hello\n\033]7501;state=blocked:kind=question:msg=T2s/\007'; read x; printf 'got %s\n' $x; exit 3"]);
        let spec = Spec { id: "t".into(), cwd: "/".into(), cols: 40, rows: 5, command: None, title: Some("test".into()), interactive: true };
        host.open(spec, cmd).unwrap();
        let wait = |f: &dyn Fn(&[Event]) -> bool| {
            for _ in 0..200 {
                if f(&events.lock().unwrap()) {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            panic!("timed out: {:?}", events.lock().unwrap());
        };
        wait(&|es| es.iter().any(|e| matches!(e, Event::Status { status: Some(r), .. } if r.state == State::Blocked)));
        let info = host.info("t").unwrap();
        assert_eq!((info.title.as_str(), info.status.unwrap().msg.as_deref()), ("test", Some("Ok?")));
        assert!(host.capture("t", None, false).unwrap().contains("hello"));
        let snap = host.snapshot("t").unwrap();
        assert!(snap.seq > 0 && snap.data.contains("hello"));
        host.write("t", "yes\n", false).unwrap();
        wait(&|es| es.iter().any(|e| matches!(e, Event::Exit { .. })));
        assert_eq!(host.exit("t").unwrap(), Some(Some(3)));
        assert!(host.capture("t", Some(1), false).unwrap().contains("got yes"));
        // The question ended with the process.
        assert!(host.info("t").unwrap().status.is_none());
        let es = events.lock().unwrap();
        let seqs: Vec<u64> = es.iter().filter_map(|e| if let Event::Data { seq, .. } = e { Some(*seq) } else { None }).collect();
        assert!(seqs.windows(2).all(|w| w[0] < w[1]));
    }
}
