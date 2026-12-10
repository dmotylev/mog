//! Lets `mog --pane` hand a file to a mog already showing files in a Rex
//! pane. Each such mog listens on a private Unix socket named after its
//! block ID; a request is one JSON line. The reply `ok` means the file was
//! taken, or for a close, that it was open and is closed now; a list is
//! answered with the files, as a line of JSON.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::pager::Msg;

/// A file for a running mog to show.
/// The version of the requests mogs send each other, as `v` in each; none
/// is version 1. Fields are only added, with defaults, so an older mog
/// takes a newer request as far as it understands it. A request of a newer
/// version, or one it cannot read, gets `unsupported` and why, so the
/// sender can say so instead of waiting.
pub const PROTOCOL: u64 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Open {
    /// Absolute path.
    pub path: PathBuf,
    /// What the file list calls it.
    pub name: String,
    /// A temporary file of piped input, to delete once read.
    pub delete: bool,
    /// Close the file instead of showing it.
    #[serde(default)]
    pub close: bool,
    /// The Rex pane that asked, where comments on the file go.
    #[serde(default)]
    pub from: Option<String>,
    /// Ask the user to review the file.
    #[serde(default)]
    pub review: bool,
    /// List the files open instead; the path is not used.
    #[serde(default)]
    pub list: bool,
}

/// An open file, as `mog --list` reports it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Listed {
    /// Its path, or its name for piped input.
    pub path: String,
    /// The one on screen.
    pub shown: bool,
    /// Annotations not sent yet.
    pub annotations: usize,
    /// The agent asked for a review, not done yet.
    pub review: bool,
    /// Changed since the user last read it.
    pub changed: bool,
}

/// The socket of the mog in Rex block `block`. Socket paths are short on
/// macOS, so the ID is hashed.
pub fn socket(block: &str) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    block.hash(&mut h);
    dir().join(format!("{:016x}.sock", h.finish()))
}

fn dir() -> PathBuf {
    let uid = rustix::process::getuid().as_raw();
    // Tests keep clear of the mogs running.
    if cfg!(test) {
        return std::env::temp_dir().join(format!("mog-test-{uid}-{}", std::process::id()));
    }
    std::env::temp_dir().join(format!("mog-{uid}"))
}

/// Removes the socket when mog quits.
pub struct Listening(PathBuf);

impl Drop for Listening {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Accepts files for the mog in `block` and passes them on as messages.
pub fn listen(block: &str, tx: Sender<Msg>) -> std::io::Result<Listening> {
    own_dir()?;
    let path = socket(block);
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path)?;
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(conn) = conn else { continue };
            let _ = conn.set_read_timeout(Some(Duration::from_secs(2)));
            let mut line = String::new();
            if BufReader::new(&conn).read_line(&mut line).is_err() {
                continue;
            }
            let req = match read_request(&line) {
                Ok(req) => req,
                Err(why) => {
                    let _ = (&conn).write_all(format!("unsupported: {why}\n").as_bytes());
                    continue;
                }
            };
            // A close or a list waits for the pager, which knows its files.
            let (done, answer) = std::sync::mpsc::channel();
            let wait = req.close || req.list;
            if tx.send(Msg::Open(req, wait.then_some(done))).is_err() {
                return;
            }
            let reply = if wait {
                answer
                    .recv_timeout(Duration::from_secs(2))
                    .unwrap_or_else(|_| "no".into())
            } else {
                "ok".into()
            };
            let _ = (&conn).write_all(format!("{reply}\n").as_bytes());
        }
    });
    Ok(Listening(path))
}

/// The private directory of the sockets, made if need be.
/// A request of any version up to this mog's.
fn read_request(line: &str) -> Result<Open, String> {
    let mut v: serde_json::Value = serde_json::from_str(line).map_err(|e| e.to_string())?;
    let version = v.get("v").map_or(Some(1), serde_json::Value::as_u64);
    match version {
        Some(n) if n <= PROTOCOL => {}
        _ => {
            return Err(format!(
                "a request from a newer mog; this one, {}, is older: restart it",
                env!("CARGO_PKG_VERSION")
            ));
        }
    }
    if let Some(o) = v.as_object_mut() {
        o.remove("v");
    }
    serde_json::from_value(v).map_err(|e| e.to_string())
}

fn own_dir() -> std::io::Result<PathBuf> {
    let d = dir();
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&d)?;
    // A shared temp directory: refuse one that others can write to.
    let meta = std::fs::metadata(&d)?;
    if meta.permissions().mode() & 0o077 != 0 {
        return Err(std::io::Error::other(format!(
            "{} is open to other users",
            d.display()
        )));
    }
    Ok(d)
}

/// The control socket of the mog with process ID `pid`. Every mog has one,
/// in a pane or not, for `mog --restart`.
fn control_socket(pid: u32) -> PathBuf {
    dir().join(format!("ctl-{pid}.sock"))
}

/// Takes `restart` requests for this mog and passes them on.
pub fn control(tx: Sender<Msg>) -> std::io::Result<Listening> {
    control_at(control_socket(std::process::id()), tx)
}

fn control_at(path: PathBuf, tx: Sender<Msg>) -> std::io::Result<Listening> {
    own_dir()?;
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path)?;
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(conn) = conn else { continue };
            let _ = conn.set_read_timeout(Some(Duration::from_secs(2)));
            let mut line = String::new();
            if BufReader::new(&conn).read_line(&mut line).is_err() {
                continue;
            }
            if line.trim() != "restart" {
                let why = "a request from a newer mog; restart this one";
                let _ = (&conn).write_all(format!("unsupported: {why}\n").as_bytes());
                continue;
            }
            let (done, answer) = std::sync::mpsc::channel();
            if tx.send(Msg::Restart(done)).is_err() {
                return;
            }
            let reply = answer
                .recv_timeout(Duration::from_secs(2))
                .unwrap_or_else(|_| "no answer".into());
            let _ = (&conn).write_all(format!("{reply}\n").as_bytes());
        }
    });
    Ok(Listening(path))
}

/// Asks every other running mog to restart: for each, `ok` or why not.
/// Sockets left by mogs that are gone are removed.
pub fn restart_all() -> Vec<(u32, String)> {
    let me = std::process::id();
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir()).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(pid) = name
            .strip_prefix("ctl-")
            .and_then(|n| n.strip_suffix(".sock"))
            .and_then(|n| n.parse::<u32>().ok())
        else {
            continue;
        };
        if pid == me {
            continue;
        }
        let Ok(mut conn) = UnixStream::connect(e.path()) else {
            let _ = std::fs::remove_file(e.path());
            continue;
        };
        let _ = conn.set_read_timeout(Some(Duration::from_secs(3)));
        if conn.write_all(b"restart\n").is_err() {
            continue;
        }
        let mut reply = String::new();
        let _ = BufReader::new(&conn).read_line(&mut reply);
        out.push((pid, reply.trim().to_string()));
    }
    out
}

/// Hands `req` to the mog in `block`; true if it took it.
pub fn send(block: &str, req: &Open) -> bool {
    ask(&socket(block), req).is_some_and(|r| r == "ok")
}

/// The files open in the mog in `block`, if it answers.
pub fn list(block: &str) -> Option<Vec<Listed>> {
    let req = Open {
        path: PathBuf::new(),
        name: String::new(),
        delete: false,
        close: false,
        from: None,
        review: false,
        list: true,
    };
    serde_json::from_str(&ask(&socket(block), &req)?).ok()
}

/// Sends `req` to the socket at `path` and gives its reply, without the
/// newline.
fn ask(path: &Path, req: &Open) -> Option<String> {
    let mut conn = UnixStream::connect(path).ok()?;
    let _ = conn.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = conn.set_write_timeout(Some(Duration::from_secs(2)));
    let mut v = serde_json::to_value(req).ok()?;
    v.as_object_mut()?.insert("v".into(), PROTOCOL.into());
    let mut msg = serde_json::to_string(&v).ok()?;
    msg.push('\n');
    conn.write_all(msg.as_bytes()).ok()?;
    let mut reply = String::new();
    BufReader::new(&conn).read_line(&mut reply).ok()?;
    reply.strip_suffix('\n').map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_say_their_version() {
        let line = r#"{"path":"/p","name":"p","delete":false}"#;
        assert_eq!(read_request(line).unwrap().name, "p", "none is version 1");
        let v1 = r#"{"v":1,"path":"/p","name":"p","delete":false,"later":true}"#;
        assert!(
            read_request(v1).is_ok(),
            "fields it does not know are ignored"
        );
        let newer = format!(
            r#"{{"v":{},"path":"/p","name":"p","delete":false}}"#,
            PROTOCOL + 1
        );
        assert!(read_request(&newer).unwrap_err().contains("newer mog"));
        assert!(read_request("restart please").is_err());
    }

    #[test]
    fn restart_asks_every_mog_and_clears_the_gone() {
        let (tx, rx) = std::sync::mpsc::channel();
        // As if another mog, and one that is gone.
        let _l = control_at(control_socket(999_999_999), tx).unwrap();
        let gone = control_socket(999_999_998);
        std::fs::write(&gone, "").unwrap();
        let pager = std::thread::spawn(move || match rx.recv().unwrap() {
            Msg::Restart(answer) => answer.send("ok".into()).unwrap(),
            _ => panic!("expected a restart"),
        });
        assert_eq!(restart_all(), [(999_999_999, "ok".to_string())]);
        pager.join().unwrap();
        assert!(!gone.exists());
    }

    #[test]
    fn hands_over_a_file() {
        let block = format!("block:test-{}", std::process::id());
        let (tx, rx) = std::sync::mpsc::channel();
        let listening = listen(&block, tx).unwrap();
        let req = Open {
            path: "/tmp/a.md".into(),
            name: "a.md".into(),
            delete: false,
            close: false,
            from: None,
            review: false,
            list: false,
        };
        assert!(send(&block, &req));
        match rx.recv().unwrap() {
            Msg::Open(got, None) => assert_eq!(got, req),
            _ => panic!("expected an open message"),
        }
        // A close is answered by the pager.
        let close = Open {
            close: true,
            ..req.clone()
        };
        let pager = std::thread::spawn(move || {
            match rx.recv().unwrap() {
                Msg::Open(got, Some(answer)) => {
                    assert!(got.close);
                    answer.send("no".into()).unwrap();
                }
                _ => panic!("expected a close message"),
            }
            rx
        });
        assert!(
            !send(&block, &close),
            "a file that is not open is not closed"
        );
        let rx = pager.join().unwrap();
        // A list is answered with the files.
        let pager = std::thread::spawn(move || match rx.recv().unwrap() {
            Msg::Open(got, Some(answer)) => {
                assert!(got.list);
                let files = vec![Listed {
                    path: "/tmp/a.md".into(),
                    shown: true,
                    annotations: 2,
                    review: true,
                    changed: false,
                }];
                answer.send(serde_json::to_string(&files).unwrap()).unwrap();
            }
            _ => panic!("expected a list message"),
        });
        let got = list(&block).unwrap();
        assert_eq!((got.len(), got[0].annotations, got[0].review), (1, 2, true));
        pager.join().unwrap();
        drop(listening);
        assert!(!socket(&block).exists());
        assert!(!send(&block, &req));
    }
}
