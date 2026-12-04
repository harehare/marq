//! `marq --termd`: the terminals' own process, so shells keep running after the app quits and are there again
//! when it reopens. It runs a `termcore::Host` and serves it on a Unix socket, one JSON object per line:
//!
//! - app → termd: `{"re": 1, "op": "open", "spec": {…}}`; the answer is `{"re": 1, "ok": …}` or `{"re": 1, "err": "…"}`
//! - termd → app: the host's events as they happen, `{"ev": "data", "id": …, "seq": …, "data": …}` and the like
//!
//! It ends by itself once it has had no terminals and no app connected for a short while. Unix only; elsewhere
//! (or when it cannot be started) the app keeps its terminals itself.

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{json, Value};

use crate::error::{Error, Result};
use crate::termcore::{Event, Host, Spec};

/// Bumped when the messages change, so an app never talks to a termd that reads them differently.
pub const PROTO: u32 = 1;
/// How long termd stays up with no terminals and nobody connected.
#[cfg(not(test))]
const IDLE: Duration = Duration::from_secs(20);

/// The socket of the termd for this executable: the installed app and a development build each have their own.
pub fn socket_path() -> PathBuf {
    let exe = std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    // FNV-1a: stable across builds, unlike std's hasher.
    let hash = exe.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3));
    dirs::home_dir().unwrap_or_default().join(".marq/run").join(format!("termd-{:08x}.sock", hash as u32))
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
enum Op {
    Hello,
    Open { spec: Spec },
    Write { id: String, data: String, #[serde(default)] user: bool },
    Resize { id: String, cols: u16, rows: u16 },
    Close { id: String },
    Ack { id: String },
    Snapshot { id: String },
    List,
    Info { id: String },
    Capture { id: String, lines: Option<usize>, #[serde(default)] ansi: bool },
    Exit { id: String },
    Shutdown,
}

#[derive(Deserialize)]
struct Req {
    re: u64,
    #[serde(flatten)]
    op: Op,
}

fn handle(host: &Host, op: Op) -> Result<Value> {
    Ok(match op {
        Op::Hello => json!({"proto": PROTO, "pid": std::process::id(), "terminals": host.list().len()}),
        Op::Open { spec } => {
            // Tests run the command bare: the user's interactive shell may start anything (zellij, tmux…).
            #[cfg(test)]
            let cmd = {
                let mut c = portable_pty::CommandBuilder::new("/bin/sh");
                c.args(["-c", spec.command.as_deref().unwrap_or("exit 0")]);
                c
            };
            #[cfg(not(test))]
            let cmd = crate::terminal::build(&spec.cwd, spec.command.as_deref(), spec.interactive);
            host.open(spec, cmd)?;
            Value::Null
        }
        Op::Write { id, data, user } => json!(host.write(&id, &data, user)?),
        Op::Resize { id, cols, rows } => json!(host.resize(&id, cols, rows)?),
        Op::Close { id } => json!(host.close(&id)),
        Op::Ack { id } => json!(host.ack(&id)),
        Op::Snapshot { id } => json!(host.snapshot(&id)?),
        Op::List => json!(host.list()),
        Op::Info { id } => json!(host.info(&id)?),
        Op::Capture { id, lines, ansi } => json!(host.capture(&id, lines, ansi)?),
        // `Some(None)` (ended, code unknown) and `None` would both be null.
        Op::Exit { id } => {
            let exit = host.exit(&id)?;
            json!({"exited": exit.is_some(), "code": exit.flatten()})
        }
        Op::Shutdown => {
            let _ = std::fs::remove_file(socket_path());
            std::process::exit(0)
        }
    })
}

type Conn = Arc<Mutex<std::os::unix::net::UnixStream>>;

fn send(conn: &Conn, v: &Value) -> bool {
    let mut line = v.to_string();
    line.push('\n');
    conn.lock().unwrap().write_all(line.as_bytes()).is_ok()
}

/// Runs termd until it has been idle for a while. Does nothing when another one already serves the socket.
pub fn serve() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::{UnixListener, UnixStream};

    let path = socket_path();
    let dir = path.parent().unwrap();
    std::fs::create_dir_all(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    if UnixStream::connect(&path).is_ok() {
        return Ok(());
    }
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path)?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;

    let clients: Arc<Mutex<Vec<Conn>>> = Arc::default();
    let to = clients.clone();
    let host = Arc::new(Host::new(Arc::new(move |ev: Event| {
        let v = json!(ev);
        to.lock().unwrap().retain(|c| send(c, &v));
    })));

    // Ends termd once nothing has needed it for a while (not in tests, where it shares the test process).
    let (h, c) = (host.clone(), clients.clone());
    #[cfg(not(test))]
    std::thread::spawn(move || {
        let mut idle_since: Option<Instant> = None;
        loop {
            std::thread::sleep(Duration::from_secs(2));
            let idle = h.list().is_empty() && c.lock().unwrap().is_empty();
            match (idle, idle_since) {
                (false, _) => idle_since = None,
                (true, None) => idle_since = Some(Instant::now()),
                (true, Some(t)) if t.elapsed() >= IDLE => {
                    let _ = std::fs::remove_file(socket_path());
                    std::process::exit(0);
                }
                _ => {}
            }
        }
    });
    #[cfg(test)]
    let _ = (h, c);

    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let Ok(read) = stream.try_clone() else { continue };
        let conn: Conn = Arc::new(Mutex::new(stream));
        clients.lock().unwrap().push(conn.clone());
        let (host, clients) = (host.clone(), clients.clone());
        std::thread::spawn(move || {
            for line in BufReader::new(read).lines() {
                let Ok(line) = line else { break };
                let reply = match serde_json::from_str::<Req>(&line) {
                    Ok(req) => match handle(&host, req.op) {
                        Ok(v) => json!({"re": req.re, "ok": v}),
                        Err(e) => json!({"re": req.re, "err": e.to_string()}),
                    },
                    Err(e) => json!({"re": serde_json::from_str::<Value>(&line).ok().and_then(|v| v["re"].as_u64()), "err": e.to_string()}),
                };
                if !send(&conn, &reply) {
                    break;
                }
            }
            clients.lock().unwrap().retain(|c| !Arc::ptr_eq(c, &conn));
        });
    }
    Ok(())
}

/// Calls waiting for their answer, by number.
type Pending = Arc<Mutex<HashMap<u64, Sender<std::result::Result<Value, String>>>>>;

/// The app's connection to termd.
pub struct Client {
    conn: Conn,
    pending: Pending,
    next: AtomicU64,
    alive: Arc<AtomicBool>,
    /// Terminals this app has opened or shown, told that they ended if termd goes away.
    known: Arc<Mutex<HashSet<String>>>,
}

impl Client {
    /// Connects to termd, starting it when it is not running. `on_event` gets its events, from a thread of
    /// the client's.
    pub fn connect(on_event: Arc<dyn Fn(Event) + Send + Sync>) -> Result<Client> {
        use std::os::unix::net::UnixStream;
        let path = socket_path();
        let stream = match UnixStream::connect(&path) {
            Ok(s) => s,
            Err(_) => {
                spawn()?;
                let until = Instant::now() + Duration::from_secs(5);
                loop {
                    match UnixStream::connect(&path) {
                        Ok(s) => break s,
                        Err(e) if Instant::now() >= until => return Err(Error::Other(format!("termd did not start: {e}"))),
                        Err(_) => std::thread::sleep(Duration::from_millis(50)),
                    }
                }
            }
        };
        let read = stream.try_clone()?;
        let client = Client {
            conn: Arc::new(Mutex::new(stream)),
            pending: Arc::default(),
            next: AtomicU64::new(1),
            alive: Arc::new(AtomicBool::new(true)),
            known: Arc::default(),
        };
        let (pending, alive, known) = (client.pending.clone(), client.alive.clone(), client.known.clone());
        std::thread::spawn(move || {
            for line in BufReader::new(read).lines() {
                let Ok(line) = line else { break };
                let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
                if let Some(re) = v["re"].as_u64() {
                    if let Some(tx) = pending.lock().unwrap().remove(&re) {
                        let _ = tx.send(match v["err"].as_str() {
                            Some(e) => Err(e.to_string()),
                            None => Ok(v["ok"].clone()),
                        });
                    }
                } else if let Ok(ev) = serde_json::from_value::<Event>(v) {
                    if let Event::Exit { id, .. } = &ev {
                        known.lock().unwrap().remove(id);
                    }
                    on_event(ev);
                }
            }
            // termd is gone, and its shells with it.
            alive.store(false, Ordering::SeqCst);
            pending.lock().unwrap().clear();
            for id in known.lock().unwrap().drain() {
                on_event(Event::Exit { id, code: None });
            }
        });
        let hello = client.call(json!({"op": "hello"}))?;
        if hello["proto"].as_u64() != Some(PROTO as u64) {
            // An older termd: let it go if it has nothing running, otherwise leave it be and keep terminals here.
            if hello["terminals"].as_u64() == Some(0) {
                let _ = client.call(json!({"op": "shutdown"}));
            }
            return Err(Error::Other(format!("termd speaks protocol {}, not {PROTO}", hello["proto"])));
        }
        Ok(client)
    }

    pub fn alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    pub fn call(&self, mut op: Value) -> Result<Value> {
        if !self.alive() {
            return Err(Error::Other("the terminal service has stopped".into()));
        }
        let re = self.next.fetch_add(1, Ordering::SeqCst);
        op["re"] = json!(re);
        let (tx, rx) = channel();
        self.pending.lock().unwrap().insert(re, tx);
        if !send(&self.conn, &op) {
            self.pending.lock().unwrap().remove(&re);
            return Err(Error::Other("the terminal service has stopped".into()));
        }
        match rx.recv_timeout(Duration::from_secs(15)) {
            Ok(r) => r.map_err(Error::Other),
            Err(_) => {
                self.pending.lock().unwrap().remove(&re);
                Err(Error::Other("the terminal service did not answer".into()))
            }
        }
    }

    pub fn track(&self, id: &str) {
        self.known.lock().unwrap().insert(id.to_string());
    }

    pub fn forget(&self, id: &str) {
        self.known.lock().unwrap().remove(id);
    }
}

/// Starts `marq --termd` on its own, outside the app's process group, so it outlives the app.
fn spawn() -> Result<()> {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    let exe = std::env::current_exe()?;
    let child = Command::new(exe)
        .arg("--termd")
        .current_dir(dirs::home_dir().unwrap_or_else(|| "/".into()))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()?;
    // Reaped if it ends while the app runs; it usually outlives the app.
    let mut child = child;
    std::thread::spawn(move || child.wait());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serves_terminals_over_its_socket() {
        std::thread::spawn(|| serve().unwrap());
        let until = Instant::now() + Duration::from_secs(5);
        while std::os::unix::net::UnixStream::connect(socket_path()).is_err() {
            assert!(Instant::now() < until, "termd did not listen");
            std::thread::sleep(Duration::from_millis(20));
        }
        let events: Arc<Mutex<Vec<Event>>> = Arc::default();
        let seen = events.clone();
        let c = Client::connect(Arc::new(move |e| seen.lock().unwrap().push(e))).unwrap();
        let spec = json!({"id": "d1", "cwd": "/", "cols": 40, "rows": 5, "command": "printf 'from termd\\n'; exit 4"});
        c.call(json!({"op": "open", "spec": spec})).unwrap();
        let until = Instant::now() + Duration::from_secs(10);
        while !events.lock().unwrap().iter().any(|e| matches!(e, Event::Exit { .. })) {
            assert!(Instant::now() < until, "no exit: {:?}", events.lock().unwrap());
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(c.call(json!({"op": "exit", "id": "d1"})).unwrap(), json!({"exited": true, "code": 4}));
        let text = c.call(json!({"op": "capture", "id": "d1"})).unwrap();
        assert!(text.as_str().unwrap().contains("from termd"), "{text}");
        assert_eq!(c.call(json!({"op": "list"})).unwrap().as_array().unwrap().len(), 1);
        assert!(c.call(json!({"op": "snapshot", "id": "nope"})).is_err());
        c.call(json!({"op": "close", "id": "d1"})).unwrap();
        assert_eq!(c.call(json!({"op": "list"})).unwrap(), json!([]));
        let _ = std::fs::remove_file(socket_path());
    }
}
