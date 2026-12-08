//! Lets `mog --pane` hand a file to a mog already showing files in a Rex
//! pane. Each such mog listens on a private Unix socket named after its
//! block ID; a request is one JSON line. The reply `ok` means the file was
//! taken, or for a close, that it was open and is closed now.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::pager::Msg;

/// A file for a running mog to show.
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
            let Ok(req) = serde_json::from_str::<Open>(&line) else {
                continue;
            };
            // A close waits for the pager, which knows whether it has the file.
            let (done, answer) = std::sync::mpsc::channel();
            let close = req.close;
            if tx.send(Msg::Open(req, close.then_some(done))).is_err() {
                return;
            }
            let ok = !close || answer.recv_timeout(Duration::from_secs(2)) == Ok(true);
            let _ = (&conn).write_all(if ok { b"ok\n" } else { b"no\n" });
        }
    });
    Ok(Listening(path))
}

/// Hands `req` to the mog in `block`; true if it took it.
pub fn send(block: &str, req: &Open) -> bool {
    send_to(&socket(block), req)
}

fn send_to(path: &Path, req: &Open) -> bool {
    let Ok(mut conn) = UnixStream::connect(path) else {
        return false;
    };
    let _ = conn.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = conn.set_write_timeout(Some(Duration::from_secs(2)));
    let Ok(mut msg) = serde_json::to_string(req) else {
        return false;
    };
    msg.push('\n');
    if conn.write_all(msg.as_bytes()).is_err() {
        return false;
    }
    let mut reply = String::new();
    BufReader::new(&conn).read_line(&mut reply).is_ok() && reply == "ok\n"
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let pager = std::thread::spawn(move || match rx.recv().unwrap() {
            Msg::Open(got, Some(answer)) => {
                assert!(got.close);
                answer.send(false).unwrap();
            }
            _ => panic!("expected a close message"),
        });
        assert!(
            !send(&block, &close),
            "a file that is not open is not closed"
        );
        pager.join().unwrap();
        drop(listening);
        assert!(!socket(&block).exists());
        assert!(!send(&block, &req));
    }
}
