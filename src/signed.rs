//! Tells a mog released by its maintainer from any other: each release's
//! `mog` is signed with Minisign 2, whose SLH-DSA signatures are expected to
//! hold even against quantum computers, and the public key is built in.
//!
//! A Minisign 2 signature file has three lines: an untrusted comment;
//! base64 of `SL`, the key's 8-byte ID and the SLH-DSA-SHA2-128s signature;
//! and the trusted comment. What is signed, with the context `minisign`, is
//! the file's SHA-256 followed by the trusted comment, which for mog names
//! the release: `mog 0.9.0`.

use std::path::{Path, PathBuf};

use base64::Engine;
use sha2::{Digest, Sha256};
use slh_dsa::{Sha2_128s, Signature, VerifyingKey};

/// The maintainer's release key.
pub const RELEASE_KEY: &str = "U0xFmC9VMlPlLS/6Ps9neeZra78XJcDs47DjRyf5oALL307KDREXC/67";

const ALG: &[u8; 2] = b"SL";
const KEY_ID: usize = 8;
const PK: usize = 32;
const SIG: usize = 7856;

/// The signature of the program file `bin`: beside it, as in a release
/// archive, or in `share/mog`, where Homebrew puts it.
pub fn signature_of(bin: &Path) -> Option<PathBuf> {
    let dir = bin.parent()?;
    [
        dir.join("mog.minisig2"),
        dir.join("../share/mog/mog.minisig2"),
    ]
    .into_iter()
    .find(|p| p.is_file())
}

/// The release `bin` is, if it is signed with `key`: its version, from the
/// trusted comment `mog VERSION`.
pub fn release(bin: &Path, key: &str) -> Result<String, String> {
    let sig = signature_of(bin).ok_or("it is not signed")?;
    let text = read_small(&sig)?;
    let comment = verify(&std::fs::read(bin).map_err(|e| e.to_string())?, &text, key)?;
    comment
        .strip_prefix("mog ")
        .filter(|v| version(v).is_some())
        .map(str::to_string)
        .ok_or_else(|| format!("it is signed as {comment:?}, not a mog release"))
}

/// Whether version `a` comes after `b`, both as `MAJOR.MINOR.PATCH`.
pub fn newer(a: &str, b: &str) -> bool {
    matches!((version(a), version(b)), (Some(a), Some(b)) if a > b)
}

fn version(v: &str) -> Option<(u64, u64, u64)> {
    let mut it = v.split('.').map(|n| n.parse::<u64>().ok());
    let r = (it.next()??, it.next()??, it.next()??);
    it.next().is_none().then_some(r)
}

/// A signature file is small; anything larger is not one.
fn read_small(p: &Path) -> Result<String, String> {
    use std::io::Read;
    let mut s = String::new();
    std::fs::File::open(p)
        .and_then(|f| f.take(64 * 1024).read_to_string(&mut s))
        .map_err(|e| format!("{}: {e}", p.display()))?;
    Ok(s)
}

/// Checks the Minisign 2 signature `sig` of `data` against the public key
/// `key`, both as Minisign writes them; the trusted comment, if it holds.
pub fn verify(data: &[u8], sig: &str, key: &str) -> Result<String, String> {
    let b64 = base64::engine::general_purpose::STANDARD;
    let key = b64
        .decode(key.trim())
        .ok()
        .filter(|k| k.len() == 2 + KEY_ID + PK && k.starts_with(ALG))
        .ok_or("not a Minisign 2 public key")?;
    let mut lines = sig.lines();
    let (Some(untrusted), Some(body), Some(trusted)) = (lines.next(), lines.next(), lines.next())
    else {
        return Err("not a Minisign signature".into());
    };
    if !untrusted.starts_with("untrusted comment: ") {
        return Err("not a Minisign signature".into());
    }
    let comment = trusted
        .strip_prefix("trusted comment: ")
        .ok_or("the signature has no trusted comment")?;
    let body = b64
        .decode(body.trim())
        .ok()
        .filter(|b| b.len() == 2 + KEY_ID + SIG)
        .ok_or("not a Minisign 2 signature")?;
    if !body.starts_with(ALG) {
        return Err("not a Minisign 2 signature".into());
    }
    if body[2..2 + KEY_ID] != key[2..2 + KEY_ID] {
        return Err("signed with another key".into());
    }
    let vk = VerifyingKey::<Sha2_128s>::try_from(&key[2 + KEY_ID..])
        .map_err(|_| "not a Minisign 2 public key")?;
    let sig = Signature::<Sha2_128s>::try_from(&body[2 + KEY_ID..])
        .map_err(|_| "not a Minisign 2 signature")?;
    let mut msg = Sha256::digest(data).to_vec();
    msg.extend_from_slice(comment.as_bytes());
    vk.try_verify_with_context(&msg, b"minisign", &sig)
        .map_err(|_| "the signature does not match".to_string())?;
    Ok(comment.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Made with minisign 2.0.1 and a throwaway key:
    // minisign -S -m mog -t "mog 9.9.9".
    const DATA: &[u8] = include_bytes!("testdata/mog");
    const SIGNED: &str = include_str!("testdata/mog.minisig2");
    const KEY: &str = include_str!("testdata/test.pub");

    #[test]
    fn minisigns_own_signatures_verify() {
        assert_eq!(verify(DATA, SIGNED, KEY), Ok("mog 9.9.9".into()));
    }

    #[test]
    fn anything_changed_does_not() {
        let mut data = DATA.to_vec();
        data[0] ^= 1;
        assert!(verify(&data, SIGNED, KEY).is_err(), "the file");
        let comment = SIGNED.replace("mog 9.9.9", "mog 9.9.10");
        assert!(verify(DATA, &comment, KEY).is_err(), "the trusted comment");
        // A bit of the signature itself, well inside it.
        let mut lines: Vec<String> = SIGNED.lines().map(str::to_string).collect();
        let mut b = lines[1].clone().into_bytes();
        b[400] = if b[400] == b'A' { b'B' } else { b'A' };
        lines[1] = String::from_utf8(b).unwrap();
        assert!(
            verify(DATA, &lines.join("\n"), KEY).is_err(),
            "the signature"
        );
        assert_eq!(
            verify(DATA, SIGNED, RELEASE_KEY),
            Err("signed with another key".into())
        );
        assert!(verify(DATA, "garbage", KEY).is_err());
    }

    #[test]
    fn releases_are_named_and_must_be_newer() {
        let d = std::env::temp_dir().join(format!("mog-test-signed-{}", std::process::id()));
        let share = d.join("share/mog");
        std::fs::create_dir_all(d.join("bin")).unwrap();
        std::fs::create_dir_all(&share).unwrap();
        let bin = d.join("bin/mog");
        std::fs::write(&bin, DATA).unwrap();
        assert_eq!(release(&bin, KEY), Err("it is not signed".into()));
        // Where Homebrew puts it.
        std::fs::write(share.join("mog.minisig2"), SIGNED).unwrap();
        assert_eq!(release(&bin, KEY), Ok("9.9.9".into()));
        let _ = std::fs::remove_dir_all(&d);
        assert!(newer("0.10.0", "0.9.9") && !newer("0.8.0", "0.8.0") && !newer("0.7.2", "0.8.0"));
        assert!(!newer("1.0", "0.1.0") && !newer("x", "0.1.0"));
    }
}
