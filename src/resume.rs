//! Coming back after Rex restarts, with Rex's Program Resume Protocol
//! (OSC 7577).
//!
//! A mog in a Rex pane keeps its state in a private file: the files it
//! shows, where each is scrolled to, unsent comments and the agent pane
//! each came from. It tells Rex that `mog --resume ID` brings it back. Rex
//! runs that after a restart if a trust rule in the user's init.lua allows
//! it:
//!
//! ```lua
//! rex.set("resume.trust.mog", { command = { "mog", "--resume", rex.match.id } })
//! ```
//!
//! Quitting mog clears the record and deletes the file; Rex closing the
//! pane does not, since that is when the record is needed.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::notes::Note;

/// One open file.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct File {
    pub path: PathBuf,
    /// The view: a block and a line within it.
    pub view: (usize, usize),
    pub source: bool,
    pub notes: Vec<Saved>,
    /// The pane that showed it, where comments go.
    pub from: Option<String>,
    /// The agent asked for a review that is not done yet.
    #[serde(default)]
    pub review: bool,
}

/// A comment, as saved.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    pub quote: String,
    pub text: String,
    pub block: usize,
    /// Which time the quote comes in its block.
    #[serde(default)]
    pub nth: usize,
}

impl From<&Note> for Saved {
    fn from(n: &Note) -> Saved {
        Saved {
            quote: n.quote.clone(),
            text: n.text.clone(),
            block: n.block,
            nth: n.nth,
        }
    }
}

impl From<&Saved> for Note {
    fn from(s: &Saved) -> Note {
        Note {
            quote: s.quote.clone(),
            text: s.text.clone(),
            block: s.block,
            nth: s.nth,
        }
    }
}

/// The state file's format, saved in it as `format`; a file without one is
/// format 1. The rule that keeps upgrades safe: a mog reads every format up
/// to its own, converting older ones in `load`, so a newer mog always takes
/// over from an older one, even when Rex resumes it after an upgrade made
/// while Rex was down. Only a file from a newer mog is refused. Change the
/// format only with a conversion, and keep a sample of each in
/// tests/resume, which the tests load.
pub const FORMAT: u64 = 1;

/// What a mog in a pane needs to come back as it was.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub files: Vec<File>,
    pub cur: usize,
    /// The options it was started with, without the file.
    pub args: Vec<String>,
    /// The picture viewer's zoom, when changed from the config's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zoom: Option<f64>,
}

/// This mog's part in the protocol, when Rex offers it.
pub struct Resume {
    token: String,
    pub id: String,
    /// What `mog` resumes as: its name if that finds this program on the
    /// PATH, which survives upgrades, else its full path.
    program: String,
    /// The state last saved, to save only changes.
    saved: Option<State>,
    /// Held while this mog runs, so its ID is not resumed twice.
    _claim: Option<Claim>,
}

/// A lock on a mog's ID, held for as long as that mog runs. The system
/// lets go of it when the process ends, however it ends.
pub struct Claim(#[allow(dead_code)] std::fs::File);

/// Claims `id` for this mog, or says that another mog is running as it.
pub fn claim(id: &str) -> Result<Option<Claim>, String> {
    let Some(file) = state_file(id).map(|f| f.with_extension("lock")) else {
        return Ok(None);
    };
    let f = std::fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&file)
        .map_err(|e| format!("{}: {e}", file.display()))?;
    match f.try_lock() {
        Ok(()) => Ok(Some(Claim(f))),
        Err(std::fs::TryLockError::WouldBlock) => Err(format!(
            "--resume {id}: that mog is still running in another pane; quit it first"
        )),
        // A file system without locks: go on without the check.
        Err(std::fs::TryLockError::Error(_)) => Ok(None),
    }
}

/// Rex's token, taken out of the environment so the programs mog starts,
/// such as rex itself, do not get it. Call before any thread starts.
pub fn take_token() -> Option<String> {
    let token = std::env::var("OSC7577_TOKEN")
        .ok()
        .filter(|t| !t.is_empty());
    // SAFETY: main calls this first, before any other thread exists.
    unsafe { std::env::remove_var("OSC7577_TOKEN") };
    token
}

impl Resume {
    /// For a mog with `token`, resuming `id` if given, with its claim on
    /// it, else a new one.
    pub fn new(token: String, id: Option<String>, claimed: Option<Claim>) -> Resume {
        let fresh = id.is_none();
        let id = id.unwrap_or_else(|| {
            let t = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            format!("{t:x}{:x}", std::process::id())
        });
        let claimed = if fresh {
            claim(&id).ok().flatten()
        } else {
            claimed
        };
        Resume {
            token,
            id,
            program: program(),
            saved: None,
            _claim: claimed,
        }
    }

    /// The report that tells Rex how to bring this mog back.
    pub fn report(&self) -> String {
        let argv = [self.program.as_str(), "--resume", &self.id]
            .iter()
            .map(|a| b64(a.as_bytes()))
            .collect::<Vec<_>>()
            .join(",");
        self.signed(&format!("argv={argv}"))
    }

    /// The report that tells Rex not to bring it back.
    pub fn clear(&self) -> String {
        self.signed("clear=1")
    }

    fn signed(&self, what: &str) -> String {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let body = format!("pid={}:time={now}:{what}", std::process::id());
        let mac = Sha256::digest(format!("{body}:{}", self.token).as_bytes());
        let hex: String = mac.iter().map(|b| format!("{b:02x}")).collect();
        format!("\x1b]7577;{body}:mac={hex}\x1b\\")
    }

    /// Saves `st` if it changed; a state with no files is deleted.
    pub fn save(&mut self, st: &State) {
        if self.saved.as_ref() == Some(st) {
            return;
        }
        let Some(file) = state_file(&self.id) else {
            return;
        };
        if st.files.is_empty() {
            let _ = std::fs::remove_file(&file);
        } else if let Ok(json) = to_json(st) {
            crate::changes::write_private_file(&file, &json);
        }
        self.saved = Some(st.clone());
    }

    /// Forgets the state, when the user quits.
    pub fn forget(&mut self) {
        if let Some(file) = state_file(&self.id) {
            let _ = std::fs::remove_file(file.with_extension("lock"));
            let _ = std::fs::remove_file(file);
        }
        self.saved = None;
    }
}

/// The saved state of mog `id`.
pub fn load(id: &str) -> Result<State, String> {
    let bad = || format!("--resume {id}: no such mog to resume");
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(bad());
    }
    let file = state_file(id).ok_or_else(bad)?;
    let json = std::fs::read_to_string(&file).map_err(|_| bad())?;
    // Used now: keep it another 30 days.
    if let Ok(f) = std::fs::File::options().append(true).open(&file) {
        let _ = f.set_modified(SystemTime::now());
    }
    from_json(&json).map_err(|e| format!("--resume {id}: {e}"))
}

/// `st` as saved, with its format.
fn to_json(st: &State) -> serde_json::Result<String> {
    let mut v = serde_json::to_value(st)?;
    if let Some(o) = v.as_object_mut() {
        o.insert("format".into(), FORMAT.into());
    }
    serde_json::to_string(&v)
}

/// A saved state of any format up to this mog's, converted to this one.
pub fn from_json(json: &str) -> Result<State, String> {
    let mut v: serde_json::Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let format = v.get("format").map_or(Some(1), serde_json::Value::as_u64);
    match format {
        Some(f) if f > FORMAT => {
            return Err(format!(
                "saved by a newer mog (format {f}; this one, {}, reads up to {FORMAT})",
                env!("CARGO_PKG_VERSION")
            ));
        }
        Some(_) => {}
        None => return Err("its format is not a number".into()),
    }
    if let Some(o) = v.as_object_mut() {
        o.remove("format");
    }
    // Conversions from older formats go here, oldest first.
    serde_json::from_value(v).map_err(|e| e.to_string())
}

/// Where the state of mog `id` is kept, to say where after a failure.
pub fn file_of(id: &str) -> Option<PathBuf> {
    state_file(id)
}

/// Where states are kept: ~/.local/state/mog/resume, or under
/// $XDG_STATE_HOME. Old ones are dropped as new ones are made.
fn state_file(id: &str) -> Option<PathBuf> {
    let dir = if cfg!(test) {
        std::env::temp_dir().join(format!("mog-test-resume-{}", std::process::id()))
    } else {
        std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| {
                std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local").join("state"))
            })?
            .join("mog")
            .join("resume")
    };
    crate::changes::private_dir(&dir).ok()?;
    prune(&dir);
    Some(dir.join(format!("{id}.json")))
}

/// Drops states unused for 30 days.
fn prune(dir: &Path) {
    const KEEP: Duration = Duration::from_secs(30 * 24 * 60 * 60);
    let now = SystemTime::now();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|t| now.duration_since(t).unwrap_or_default() > KEEP);
        // A lock still held belongs to a mog that is running.
        let held = e.path().extension().is_some_and(|x| x == "lock")
            && std::fs::File::open(e.path()).is_ok_and(|f| f.try_lock_shared().is_err());
        if old && !held {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Forgets the saved state of `id`, once read by a mog restarted outside
/// Rex's protocol, which has no record to keep it for.
pub fn discard(id: &str) {
    if let Some(file) = state_file(id) {
        let _ = std::fs::remove_file(file);
    }
}

/// The file `program`, as `program()` gives it, runs.
pub fn program_file(program: &str) -> Option<PathBuf> {
    if program.contains('/') {
        return Some(PathBuf::from(program));
    }
    std::env::split_paths(&std::env::var_os("PATH")?)
        .filter(|d| d.is_absolute())
        .map(|d| d.join(program))
        .find(|p| p.is_file())
}

/// `mog` if the PATH finds this program by that name, else its path.
pub fn program() -> String {
    let me = std::env::current_exe().ok();
    let real = me.as_ref().and_then(|p| std::fs::canonicalize(p).ok());
    let on_path = std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path)
            .filter(|d| d.is_absolute())
            .map(|d| d.join("mog"))
            .find(|p| p.is_file())
            .and_then(|p| std::fs::canonicalize(p).ok())
            .is_some_and(|p| Some(p) == real)
    });
    match me {
        Some(_) if on_path => "mog".into(),
        Some(p) => p.display().to_string(),
        None => "mog".into(),
    }
}

/// Standard base64, padded.
fn b64(data: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (k, &b)| n | (b as u32) << (16 - 8 * k));
        for k in 0..4 {
            if k <= chunk.len() {
                out.push(ABC[(n >> (18 - 6 * k) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_older_format_still_loads() {
        // As 0.10 saved it, before formats had a number. Each format gets a
        // sample here; a mog that cannot load one fails this test.
        let st = from_json(include_str!("../tests/resume/format-1.json")).unwrap();
        assert_eq!((st.files.len(), st.cur), (2, 1));
        let f = &st.files[0];
        assert_eq!(f.path, PathBuf::from("/tmp/mog-test/plan.md"));
        assert_eq!((f.view, f.review), ((3, 1), true));
        assert_eq!(f.notes[0].text, "Why not Redis?\nWe already run it.");
        assert!(st.files[1].source && st.files[1].from.is_none());
        assert_eq!(st.args, ["--size", "55", "--theme", "term"]);
        // What this mog saves says its format, and loads again.
        let json = to_json(&st).unwrap();
        assert!(json.contains(&format!("\"format\":{FORMAT}")));
        assert_eq!(from_json(&json).unwrap(), st);
    }

    #[test]
    fn a_newer_format_is_refused_plainly() {
        let newer = format!(
            "{{\"format\":{},\"files\":[],\"cur\":0,\"args\":[]}}",
            FORMAT + 1
        );
        let err = from_json(&newer).unwrap_err();
        assert!(err.contains("saved by a newer mog"), "{err}");
        assert!(from_json("{\"format\":\"two\"}").is_err());
    }

    #[test]
    fn base64_as_the_protocol_has_it() {
        assert_eq!(b64(b"nvim"), "bnZpbQ==");
        assert_eq!(b64(b"-S"), "LVM=");
        assert_eq!(b64(b"lazygit"), "bGF6eWdpdA==");
    }

    #[test]
    fn reports_are_signed_as_the_protocol_example() {
        // The protocol's own example: token, body and the mac it gives.
        let body = "pid=74877:time=1795543200:clear=1";
        let mac = Sha256::digest(format!("{body}:dummy-token-replace-me").as_bytes());
        let hex: String = mac.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            hex,
            "c30603369f98fef581a4098be889175b0c74f0641e49f8b25f4326cb38f97c93"
        );
        let r = Resume::new("t".into(), Some("abc".into()), None);
        let rep = r.report();
        assert!(
            rep.starts_with("\x1b]7577;pid=") && rep.ends_with("\x1b\\"),
            "{rep:?}"
        );
        assert!(rep.contains(&format!(",{},{}:mac=", b64(b"--resume"), b64(b"abc"))));
        assert!(r.clear().contains(":clear=1:mac="));
    }

    #[test]
    fn states_are_saved_loaded_and_forgotten() {
        let mut r = Resume::new("t".into(), None, None);
        // Running, its ID cannot be claimed again.
        assert!(claim(&r.id).is_err_and(|e| e.contains("still running")));
        assert!(r.id.chars().all(|c| c.is_ascii_alphanumeric()));
        let st = State {
            files: vec![File {
                path: "/p/plan.md".into(),
                view: (3, 1),
                source: true,
                notes: vec![Saved {
                    quote: "q".into(),
                    text: "t".into(),
                    block: 2,
                    nth: 0,
                }],
                from: Some("block:1".into()),
                review: true,
            }],
            cur: 0,
            args: vec!["--theme=forest".into()],
            zoom: Some(1.5625),
        };
        r.save(&st);
        assert_eq!(load(&r.id), Ok(st));
        assert!(load("../etc").is_err() && load("nope").is_err());
        r.forget();
        assert!(load(&r.id).is_err());
        let id = r.id.clone();
        drop(r);
        let again = claim(&id).unwrap();
        assert!(again.is_some(), "free once its mog has gone");
    }
}
