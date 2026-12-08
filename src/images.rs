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
            .is_some_and(|e| e.eq_ignore_ascii_case("svg") || e.eq_ignore_ascii_case("svgz"));
        return if svg || looks_like_svg(&data) {
            render_svg(&data)
        } else {
            Err("unknown image format".into())
        };
    }
    let (w, h) = reader()?.into_dimensions().map_err(|e| e.to_string())?;
    if w == 0 || h == 0 || w as u64 * h as u64 > MAX_IMAGE_PIXELS {
        return Err(format!("unsupported size {w}x{h}"));
    }
    Ok(reader()?.decode().map_err(|e| e.to_string())?.to_rgba8())
}

/// The system's fonts, for text in SVGs, loaded once.
fn svg_fonts() -> std::sync::Arc<resvg::usvg::fontdb::Database> {
    use std::sync::{Arc, OnceLock};
    static FONTS: OnceLock<Arc<resvg::usvg::fontdb::Database>> = OnceLock::new();
    Arc::clone(FONTS.get_or_init(|| {
        let mut db = resvg::usvg::fontdb::Database::new();
        db.load_system_fonts();
        // The generic names default to fonts Linux seldom has, as Arial:
        // each is the first of these the system has.
        let has = |db: &resvg::usvg::fontdb::Database, name: &str| {
            db.faces()
                .any(|f| f.families.iter().any(|(n, _)| n == name))
        };
        let pick = |db: &resvg::usvg::fontdb::Database, names: &[&str]| {
            names.iter().find(|n| has(db, n)).map(|n| n.to_string())
        };
        let sans = [
            "Helvetica",
            "Arial",
            "DejaVu Sans",
            "Liberation Sans",
            "Noto Sans",
        ];
        let serif = [
            "Times",
            "Times New Roman",
            "DejaVu Serif",
            "Liberation Serif",
            "Noto Serif",
        ];
        let mono = [
            "Menlo",
            "Courier New",
            "DejaVu Sans Mono",
            "Liberation Mono",
            "Noto Sans Mono",
        ];
        if let Some(f) = pick(&db, &sans) {
            db.set_sans_serif_family(f);
        }
        if let Some(f) = pick(&db, &serif) {
            db.set_serif_family(f);
        }
        if let Some(f) = pick(&db, &mono) {
            db.set_monospace_family(f);
        }
        Arc::new(db)
    }))
}

/// Whether `data` starts as an SVG does, after any XML prologue.
fn looks_like_svg(data: &[u8]) -> bool {
    let head = String::from_utf8_lossy(&data[..data.len().min(1024)]).to_ascii_lowercase();
    head.contains("<svg")
}

/// An SVG drawn at its own size, one pixel per CSS pixel, as other
/// pictures are. Pictures it refers to by file are left out; ones inside
/// it, as data, are drawn. Text uses the system's fonts.
fn render_svg(data: &[u8]) -> Result<RgbaImage, String> {
    use resvg::{tiny_skia, usvg};
    let mut opt = usvg::Options {
        fontdb: svg_fonts(),
        ..usvg::Options::default()
    };
    opt.image_href_resolver.resolve_string = Box::new(|_, _| None);
    let tree = usvg::Tree::from_data(data, &opt).map_err(|e| format!("SVG: {e}"))?;
    let size = tree.size().to_int_size();
    let (w, h) = (size.width(), size.height());
    if w == 0 || h == 0 || w as u64 * h as u64 > MAX_IMAGE_PIXELS {
        return Err(format!("unsupported size {w}x{h}"));
    }
    let mut pm = tiny_skia::Pixmap::new(w, h).ok_or("SVG: no room to draw it")?;
    resvg::render(&tree, tiny_skia::Transform::default(), &mut pm.as_mut());
    let px: Vec<u8> = pm
        .pixels()
        .iter()
        .flat_map(|p| {
            let c = p.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect();
    RgbaImage::from_raw(w, h, px).ok_or_else(|| "SVG: bad size".into())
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
        // SVG, at its own size: a red square, and text in a system font.
        let svg = dir.path().join("b.svg");
        std::fs::write(
            &svg,
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="20">
                 <rect width="20" height="20" fill="red"/>
                 <text x="30" y="15" font-family="sans-serif" font-size="14">cat</text>
               </svg>"#,
        )
        .unwrap();
        let px = decode_image(&svg).unwrap();
        assert_eq!((px.width(), px.height()), (120, 20));
        assert_eq!(px.get_pixel(5, 5).0, [255, 0, 0, 255]);
        // Where there are fonts: a bare CI machine has none.
        assert!(
            svg_fonts().is_empty()
                || (30..60).any(|x| (2..18).any(|y| px.get_pixel(x, y).0[3] > 0)),
            "the text is drawn"
        );
        // Found by its content too, whatever its name.
        let named = dir.path().join("badge");
        std::fs::copy(&svg, &named).unwrap();
        assert_eq!(decode_image(&named).unwrap().width(), 120);
        // A file it refers to is not read.
        RgbaImage::from_pixel(10, 10, image::Rgba([0, 0, 255, 255]))
            .save(dir.path().join("secret.png"))
            .unwrap();
        let peek = dir.path().join("c.svg");
        let secret = dir.path().join("secret.png");
        std::fs::write(
            &peek,
            format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10">
                     <image href="{}" width="10" height="10"/>
                   </svg>"#,
                secret.display()
            ),
        )
        .unwrap();
        let px = decode_image(&peek).unwrap();
        assert!(px.pixels().all(|p| p.0[3] == 0), "left out");
        std::fs::write(&svg, "<svg").unwrap();
        assert!(decode_image(&svg).unwrap_err().starts_with("SVG"));
    }
}
