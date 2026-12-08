//! Pictures on the internet, fetched in the background with the system's
//! curl and kept on disk for a day.
//!
//! Only https, redirects included. A host is looked up here and must not
//! be on this machine or a local network; curl is then pinned to the
//! address checked, so a second lookup cannot point it elsewhere. No proxy,
//! no curl config, at most `MAX_BYTES` and `TIMEOUT` a picture.

use std::net::{IpAddr, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

/// The most a picture may take, to fetch or to keep.
const MAX_BYTES: u64 = 16 << 20;
/// How long a fetch may take, redirects included.
const TIMEOUT: Duration = Duration::from_secs(10);
/// Redirects followed.
const HOPS: usize = 4;
/// A picture fetched is used this long before it is fetched again.
const FRESH: Duration = Duration::from_secs(24 * 60 * 60);
/// Kept no longer than this after it was fetched.
const KEEP: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// And no more than this much in all, dropping the oldest first.
const MAX_CACHE: u64 = 128 << 20;

/// Whether mog fetches the picture at `dest`: an https address.
pub fn is_remote(dest: &str) -> bool {
    dest.trim()
        .get(..8)
        .is_some_and(|s| s.eq_ignore_ascii_case("https://"))
}

/// Where fetched pictures are kept: ~/.cache/mog/img, or under
/// $XDG_CACHE_HOME.
fn cache_dir() -> Option<PathBuf> {
    if cfg!(test) {
        return Some(std::env::temp_dir().join(format!("mog-test-img-{}", std::process::id())));
    }
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))?;
    Some(base.join("mog").join("img"))
}

/// The file the picture at `url` is kept in: named by the address, with
/// its extension, which tells an SVG.
fn kept(dir: &Path, url: &str) -> PathBuf {
    let h = url.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
        (h ^ b as u64).wrapping_mul(0x0100_0000_01b3)
    });
    let path = url.split(['?', '#']).next().unwrap_or("");
    let ext = path
        .rsplit_once('/')
        .and_then(|(_, name)| name.rsplit_once('.'))
        .map(|(_, e)| e.to_ascii_lowercase())
        .filter(|e| {
            [
                "png", "jpg", "jpeg", "gif", "webp", "bmp", "tif", "tiff", "svg",
            ]
            .contains(&e.as_str())
        })
        .map(|e| format!(".{e}"))
        .unwrap_or_default();
    dir.join(format!("{h:016x}{ext}"))
}

/// The picture at `url`, fetched or kept from before: the file it is in.
pub fn fetch(url: &str) -> Result<PathBuf, String> {
    let url = url.trim();
    let dir = cache_dir().ok_or("no cache directory")?;
    let file = kept(&dir, url);
    if let Ok(m) = std::fs::metadata(&file)
        && m.modified()
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age < FRESH)
    {
        return Ok(file);
    }
    crate::changes::private_dir(&dir).map_err(|e| e.to_string())?;
    let tmp = tempfile::Builder::new()
        .prefix(".fetch")
        .tempfile_in(&dir)
        .map_err(|e| e.to_string())?;
    let start = std::time::Instant::now();
    let mut at = url.to_string();
    for _ in 0..=HOPS {
        let left = TIMEOUT.saturating_sub(start.elapsed());
        if left.is_zero() {
            return Err("timed out".into());
        }
        match get(&at, tmp.path(), left)? {
            Got::Done => {
                let len = std::fs::metadata(tmp.path())
                    .map_err(|e| e.to_string())?
                    .len();
                if len > MAX_BYTES {
                    return Err(format!("larger than {} MB", MAX_BYTES >> 20));
                }
                tmp.persist(&file).map_err(|e| e.to_string())?;
                prune(&dir);
                return Ok(file);
            }
            Got::Moved(to) => at = to,
        }
    }
    Err("too many redirects".into())
}

enum Got {
    Done,
    Moved(String),
}

/// One request, without following redirects: they are checked here first.
fn get(url: &str, out: &Path, time: Duration) -> Result<Got, String> {
    let (host, port) = target(url)?;
    let mut cmd = Command::new("curl");
    // -q first: no ~/.curlrc.
    cmd.args(["-q", "--silent", "--show-error", "--proto", "=https"])
        .args(["--noproxy", "*", "--max-filesize", &MAX_BYTES.to_string()])
        .args(["--max-time", &format!("{:.1}", time.as_secs_f32().max(0.1))])
        .args(["-o".as_ref(), out.as_os_str()])
        .args(["-w", "%{http_code} %{redirect_url}"]);
    match host.parse::<IpAddr>() {
        Ok(ip) if !public(ip) => return Err("a local address".into()),
        Ok(_) => {}
        Err(_) => {
            let ip = address(&host, port)?;
            let ip = match ip {
                IpAddr::V6(v6) => format!("[{v6}]"),
                v4 => v4.to_string(),
            };
            cmd.args(["--resolve", &format!("{host}:{port}:{ip}")]);
        }
    }
    cmd.args(["--", url]);
    let o = cmd.output().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => "curl not found".to_string(),
        _ => e.to_string(),
    })?;
    let said = String::from_utf8_lossy(&o.stdout);
    let (code, moved) = said.trim().split_once(' ').unwrap_or((said.trim(), ""));
    if !o.status.success() {
        let err = String::from_utf8_lossy(&o.stderr);
        let err = err.trim().trim_start_matches("curl: ");
        return Err(if err.is_empty() {
            "could not fetch"
        } else {
            err
        }
        .to_string());
    }
    match code {
        "200" => Ok(Got::Done),
        "301" | "302" | "303" | "307" | "308" if !moved.is_empty() => {
            Ok(Got::Moved(moved.to_string()))
        }
        c => Err(format!("HTTP {c}")),
    }
}

/// The host and port of an https address; no user names in it.
fn target(url: &str) -> Result<(String, u16), String> {
    if !is_remote(url) {
        return Err("not https".into());
    }
    let rest = &url[8..];
    let auth = &rest[..rest.find(['/', '?', '#']).unwrap_or(rest.len())];
    if auth.contains('@') {
        return Err("a user name in the address".into());
    }
    let (host, port) = match auth.strip_prefix('[') {
        Some(v6) => {
            let (h, r) = v6.split_once(']').ok_or("a bad address")?;
            (h, r.strip_prefix(':'))
        }
        None => match auth.rsplit_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (auth, None),
        },
    };
    let port = match port {
        Some(p) => p.parse().map_err(|_| "a bad port")?,
        None => 443,
    };
    let ok = |c: char| c.is_ascii_alphanumeric() || ".-:".contains(c);
    if host.is_empty() || !host.chars().all(ok) {
        return Err("a bad host".into());
    }
    Ok((host.to_ascii_lowercase(), port))
}

/// The address to fetch from, if every one the host has is public.
fn address(host: &str, port: u16) -> Result<IpAddr, String> {
    let all: Vec<IpAddr> = (host, port)
        .to_socket_addrs()
        .map_err(|e| e.to_string())?
        .map(|a| a.ip())
        .collect();
    if all.iter().any(|&ip| !public(ip)) {
        return Err("a local address".into());
    }
    all.first().copied().ok_or_else(|| "no address".into())
}

/// Whether `ip` is on the internet: not this machine, a local network, or
/// reserved.
fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => {
            let o = a.octets();
            !(a.is_loopback()
                || a.is_private()
                || a.is_link_local()
                || a.is_unspecified()
                || a.is_broadcast()
                || a.is_multicast()
                || a.is_documentation()
                || o[0] == 0
                || o[0] >= 240
                || (o[0] == 100 && o[1] & 0xc0 == 64)) // shared, as by carriers
        }
        IpAddr::V6(a) => {
            if let Some(v4) = a.to_ipv4_mapped() {
                return public(IpAddr::V4(v4));
            }
            let s = a.segments()[0];
            !(a.is_loopback()
                || a.is_unspecified()
                || a.is_multicast()
                || s & 0xfe00 == 0xfc00 // unique local
                || s & 0xffc0 == 0xfe80) // link local
        }
    }
}

/// Drops pictures kept past `KEEP`, then the oldest past `MAX_CACHE`.
fn prune(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let now = SystemTime::now();
    let mut kept: Vec<(SystemTime, u64, PathBuf)> = Vec::new();
    for e in rd.flatten() {
        let Ok(m) = e.metadata() else { continue };
        let when = m.modified().unwrap_or(now);
        if now.duration_since(when).unwrap_or_default() > KEEP {
            let _ = std::fs::remove_file(e.path());
        } else {
            kept.push((when, m.len(), e.path()));
        }
    }
    kept.sort();
    let mut total: u64 = kept.iter().map(|k| k.1).sum();
    for (_, len, p) in kept {
        if total <= MAX_CACHE {
            break;
        }
        let _ = std::fs::remove_file(p);
        total -= len;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_https_to_public_hosts() {
        assert!(is_remote("https://e.x/a.png") && is_remote(" HTTPS://e.x/a.png"));
        assert!(!is_remote("http://e.x/a.png") && !is_remote("a.png"));
        assert_eq!(
            target("https://Example.com/a.png?x=1"),
            Ok(("example.com".into(), 443))
        );
        assert_eq!(target("https://e.x:8443/a"), Ok(("e.x".into(), 8443)));
        assert_eq!(
            target("https://[2001:db8::1]:444/a"),
            Ok(("2001:db8::1".into(), 444))
        );
        assert!(target("https://me@e.x/a").is_err(), "no user names");
        assert!(target("https://e.x:port/a").is_err());
        assert!(target("http://e.x/a").is_err());
        for local in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "::1",
            "fd00::1",
            "fe80::1",
            "::ffff:127.0.0.1",
        ] {
            assert!(!public(local.parse().unwrap()), "{local}");
        }
        assert!(public("93.184.215.14".parse().unwrap()));
        assert!(public("2606:4700::1".parse().unwrap()));
        // A local address is refused before anything is fetched.
        let out = std::env::temp_dir().join("mog-test-never");
        assert_eq!(
            get("https://127.0.0.1/a.png", &out, TIMEOUT)
                .err()
                .as_deref(),
            Some("a local address")
        );
        assert_eq!(
            get("https://localhost/a.png", &out, TIMEOUT)
                .err()
                .as_deref(),
            Some("a local address")
        );
    }

    #[test]
    fn kept_by_address_with_its_extension() {
        let d = Path::new("/c");
        let a = kept(d, "https://e.x/cat.SVG?v=2");
        assert!(a.to_str().unwrap().ends_with(".svg"));
        assert!(kept(d, "https://e.x/pic").extension().is_none());
        assert_ne!(a, kept(d, "https://e.x/cat.svg?v=3"));
    }
}
