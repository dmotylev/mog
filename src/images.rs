//! Local image files referenced from Markdown.

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use image::{ImageReader, RgbaImage};

const MAX_IMAGE_BYTES: u64 = 64 << 20;
const MAX_IMAGE_PIXELS: u64 = 100_000_000;

/// Resolves a Markdown image destination to a file, relative to `dir`.
/// URLs are not fetched, so they give `None`.
pub fn local_image(dest: &str, dir: &Path) -> Option<PathBuf> {
    let dest = dest.trim();
    if dest.is_empty() || dest.starts_with("//") {
        return None;
    }
    let mut path = dest.to_string();
    if let Some((scheme, rest)) = dest.split_once(':') {
        let is_scheme = scheme.len() > 1 // leave room for C:\ on other systems
            && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c));
        if is_scheme {
            if !scheme.eq_ignore_ascii_case("file") {
                return None;
            }
            let rest = rest.strip_prefix("//")?;
            let (host, p) = rest.split_at(rest.find('/')?);
            if !host.is_empty() && host != "localhost" {
                return None;
            }
            path = p.to_string();
        }
    }
    let path = dir.join(path); // keeps absolute paths as they are
    // Markdown destinations are often percent-encoded, as in my%20image.png.
    if !path.exists()
        && let Some(decoded) = path.to_str().and_then(percent_decode)
    {
        return Some(PathBuf::from(decoded));
    }
    Some(path)
}

fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let h = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(h, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Identifies the file's current contents, so reloading picks up edits.
pub fn image_key(path: &Path) -> Result<String, String> {
    let st = match std::fs::metadata(path) {
        Ok(st) => st,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err("not found".into()),
        Err(e) => return Err(e.to_string()),
    };
    if !st.is_file() {
        return Err("not a regular file".into());
    }
    if st.len() > MAX_IMAGE_BYTES {
        return Err(format!("larger than {} MB", MAX_IMAGE_BYTES >> 20));
    }
    let mtime = st
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .unwrap_or_default();
    Ok(format!(
        "img\n{}\n{}\n{}",
        path.display(),
        st.len(),
        mtime.as_nanos()
    ))
}

pub fn decode_image(path: &Path) -> Result<RgbaImage, String> {
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    if data.len() as u64 > MAX_IMAGE_BYTES {
        return Err(format!("larger than {} MB", MAX_IMAGE_BYTES >> 20));
    }
    let reader = || {
        ImageReader::new(Cursor::new(&data))
            .with_guessed_format()
            .map_err(|e| e.to_string())
    };
    if reader()?.format().is_none() {
        let svg = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("svg"));
        return Err(if svg {
            "SVG is not supported"
        } else {
            "unknown image format"
        }
        .into());
    }
    let (w, h) = reader()?.into_dimensions().map_err(|e| e.to_string())?;
    if w == 0 || h == 0 || w as u64 * h as u64 > MAX_IMAGE_PIXELS {
        return Err(format!("unsupported size {w}x{h}"));
    }
    Ok(reader()?.decode().map_err(|e| e.to_string())?.to_rgba8())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_paths() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        std::fs::write(d.join("my image.png"), b"").unwrap();
        let s = |p: PathBuf| p.to_string_lossy().into_owned();
        for (dest, want) in [
            ("a/b.png", Some(s(d.join("a/b.png")))),
            ("/abs/c.png", Some("/abs/c.png".into())),
            ("my%20image.png", Some(s(d.join("my image.png")))),
            ("file:///abs/d.png", Some("/abs/d.png".into())),
            ("file://localhost/abs/e.png", Some("/abs/e.png".into())),
            ("https://example.com/x.png", None),
            ("//example.com/x.png", None),
            ("data:image/png;base64,AAAA", None),
            ("file://host/x.png", None),
            ("", None),
        ] {
            assert_eq!(local_image(dest, d).map(s), want, "{dest:?}");
        }
        assert!(image_key(d).is_err(), "directories must be refused");
        assert!(
            image_key(Path::new("/dev/zero")).is_err(),
            "devices must be refused"
        );
        assert_eq!(image_key(&d.join("nope.png")).unwrap_err(), "not found");
    }

    #[test]
    fn decoding() {
        let dir = tempfile::tempdir().unwrap();
        let png = dir.path().join("a.png");
        RgbaImage::new(300, 100).save(&png).unwrap();
        assert_eq!(decode_image(&png).unwrap().width(), 300);
        let svg = dir.path().join("b.svg");
        std::fs::write(&svg, "<svg/>").unwrap();
        assert!(decode_image(&svg).unwrap_err().contains("SVG"));
    }
}
