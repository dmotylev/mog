//! Pixels: kitty uploads, heading pictures and scaling.

use std::cell::Cell;
use std::io::Write;

use ab_glyph::{Font, FontVec, GlyphId, PxScale, ScaleFont, point};
use base64::Engine;
use image::{Rgba, RgbaImage, imageops};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

pub type Rgb = [u8; 3];

/// An image the terminal holds under `id`. It is drawn on first use, at
/// exactly the size of the cells it covers.
pub struct Img {
    pub id: u32,
    pub sent: Cell<bool>,
    pub render: Box<dyn Fn() -> RgbaImage>,
}

impl Img {
    /// Appends a chunked kitty graphics upload: RGBA with zlib, as
    /// kitty_probe.py verified.
    pub fn transmit(&self, b: &mut Vec<u8>) {
        let px = (self.render)();
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        z.write_all(px.as_raw()).expect("writing to memory");
        let data = base64::engine::general_purpose::STANDARD
            .encode(z.finish().expect("writing to memory"));
        let chunks: Vec<&[u8]> = data.as_bytes().chunks(4096).collect();
        for (i, chunk) in chunks.iter().enumerate() {
            let more = u8::from(i + 1 < chunks.len());
            if i == 0 {
                let (id, w, h) = (self.id, px.width(), px.height());
                let _ = write!(b, "\x1b_Ga=t,q=2,f=32,o=z,i={id},s={w},v={h},m={more};");
            } else {
                let _ = write!(b, "\x1b_Gq=2,m={more};");
            }
            b.extend_from_slice(chunk);
            b.extend_from_slice(b"\x1b\\");
        }
        self.sent.set(true);
    }
}

pub fn solid(w: u32, h: u32, c: Rgb) -> RgbaImage {
    RgbaImage::from_pixel(w, h, Rgba([c[0], c[1], c[2], 255]))
}

pub fn hex(c: Rgb) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

pub fn dark(c: Rgb) -> bool {
    299 * c[0] as u32 + 587 * c[1] as u32 + 114 * (c[2] as u32) < 128 * 1000
}

const GO_BOLD: &[u8] = include_bytes!("../fonts/Go-Bold.ttf");

/// Draws large headings.
pub struct Heads {
    font: FontVec,
}

/// How a heading is broken into lines at a given font size.
#[derive(Clone, Debug)]
pub struct HeadLayout {
    pub lines: Vec<String>,
    /// Terminal rows per line of heading.
    pub rows: usize,
    pub cols: usize,
    size: f32,
}

pub fn head_rows(level: u8) -> usize {
    if level == 1 { 3 } else { 2 }
}

impl Heads {
    /// Uses the first face of `data` (TTF, OTF or TTC), or Go Bold.
    pub fn new(data: Option<Vec<u8>>) -> Result<Heads, String> {
        let font = FontVec::try_from_vec_and_index(data.unwrap_or_else(|| GO_BOLD.to_vec()), 0)
            .map_err(|e| e.to_string())?;
        Ok(Heads { font })
    }

    fn covers(&self, s: &str) -> bool {
        s.chars().all(|c| self.font.glyph_id(c) != GlyphId(0))
    }

    fn scale(&self, size: f32) -> PxScale {
        // Sizes are in em, like CSS; ab_glyph scales by ascent - descent.
        self.font
            .pt_to_px_scale(size)
            .unwrap_or(PxScale::from(size))
    }

    fn measure(&self, s: &str, size: f32) -> f32 {
        let f = self.font.as_scaled(self.scale(size));
        let mut x = 0.0;
        let mut prev = None;
        for c in s.chars() {
            let g = f.glyph_id(c);
            if let Some(p) = prev {
                x += f.kern(p, g);
            }
            x += f.h_advance(g);
            prev = Some(g);
        }
        x
    }

    /// Wraps a heading by pixel width. It declines when the image could not
    /// cover the real text underneath, or when text would be a better choice.
    pub fn plan(&self, s: &str, level: u8, w: usize, cw: usize, ch: usize) -> Option<HeadLayout> {
        let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
        if s.is_empty() || w < 20 || cw < 1 || ch < 1 || !self.covers(&s) {
            return None;
        }
        let rows = head_rows(level);
        let size = (rows * ch * 68 / 100) as f32;
        let px = |s: &str| self.measure(s, size).ceil() as usize + cw / 2;
        let max = w * cw;
        let mut lines = Vec::new();
        let mut cur = String::new();
        for word in s.split(' ') {
            let attempt = if cur.is_empty() {
                word.to_string()
            } else {
                format!("{cur} {word}")
            };
            if px(&attempt) <= max {
                cur = attempt;
                continue;
            }
            if !cur.is_empty() {
                lines.push(std::mem::take(&mut cur));
            }
            for g in word.graphemes(true) {
                if !cur.is_empty() && px(&format!("{cur}{g}")) > max {
                    lines.push(std::mem::take(&mut cur));
                }
                cur.push_str(g);
            }
        }
        lines.push(cur);
        let cols = lines
            .iter()
            .map(|ln| px(ln).div_ceil(cw).max(ln.width()))
            .max()
            .unwrap_or(0);
        if cols > w || lines.len() > 8 {
            return None;
        }
        Some(HeadLayout {
            lines,
            rows,
            cols,
            size,
        })
    }

    pub fn draw(&self, p: &HeadLayout, cw: usize, ch: usize, fg: Rgb, bg: Rgb) -> RgbaImage {
        let line_h = (p.rows * ch) as f32;
        let mut im = solid(
            (p.cols * cw) as u32,
            (p.rows * ch * p.lines.len()) as u32,
            bg,
        );
        let f = self.font.as_scaled(self.scale(p.size));
        let pad = (line_h - (f.ascent() - f.descent())) / 2.0;
        for (i, ln) in p.lines.iter().enumerate() {
            let base = i as f32 * line_h + pad + f.ascent();
            let mut x = 0.0;
            let mut prev = None;
            for c in ln.chars() {
                let id = f.glyph_id(c);
                if let Some(p) = prev {
                    x += f.kern(p, id);
                }
                prev = Some(id);
                let g = id.with_scale_and_position(f.scale(), point(x, base));
                x += f.h_advance(id);
                let Some(o) = self.font.outline_glyph(g) else {
                    continue;
                };
                let r = o.px_bounds();
                o.draw(|gx, gy, cov| {
                    let (px, py) = (r.min.x as i32 + gx as i32, r.min.y as i32 + gy as i32);
                    if px < 0 || py < 0 || px as u32 >= im.width() || py as u32 >= im.height() {
                        return;
                    }
                    let d = im.get_pixel_mut(px as u32, py as u32);
                    for (v, f) in d.0.iter_mut().zip(fg) {
                        *v = (f as f32 * cov + *v as f32 * (1.0 - cov)).round() as u8;
                    }
                });
            }
        }
        im
    }
}

/// Device pixels per CSS pixel in rendered diagrams.
pub const MERMAID_SCALE: f32 = 3.0;
/// CSS pixels of a picture shown per terminal row.
const CSS_PER_ROW: f64 = 22.0;
const MAX_PIXELS: f64 = 8000.0;

/// The drawn size and cell box of a `sw` x `sh` image with `scale` pixels per
/// CSS pixel. CSS pixels are shown at the size a browser would show them next
/// to text of the terminal's size, but never wider than `w` columns.
pub fn fit(
    sw: u32,
    sh: u32,
    scale: f32,
    w: usize,
    cw: usize,
    ch: usize,
) -> (u32, u32, usize, usize) {
    let k = (ch as f64 / CSS_PER_ROW / scale as f64)
        .min((w * cw) as f64 / sw as f64)
        .min(MAX_PIXELS / sh as f64);
    let dw = ((sw as f64 * k) as u32).max(1);
    let dh = ((sh as f64 * k) as u32).max(1);
    (
        dw,
        dh,
        (dw as usize).div_ceil(cw),
        (dh as usize).div_ceil(ch),
    )
}

/// `src` scaled to `dw` x `dh` over a `w` x `h` background.
pub fn scaled(src: &RgbaImage, dw: u32, dh: u32, w: u32, h: u32, bg: Rgb) -> RgbaImage {
    let mut im = solid(w, h, bg);
    let small = imageops::resize(src, dw, dh, imageops::FilterType::CatmullRom);
    imageops::overlay(&mut im, &small, 0, 0);
    im
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heading_covers_text() {
        let h = Heads::new(None).unwrap();
        for (cw, ch) in [(20, 45), (23, 50), (41, 90), (8, 16)] {
            for w in [20, 31, 145] {
                for level in 1..=2 {
                    let Some(p) = h.plan(
                        "illicit lilt: a fairly long heading, Überschrift Заголовок",
                        level,
                        w,
                        cw,
                        ch,
                    ) else {
                        continue;
                    };
                    assert!(p.cols <= w, "{cw}x{ch} w={w}: {} cols", p.cols);
                    for ln in &p.lines {
                        assert!(ln.width() <= p.cols, "text wider than image: {ln:?}");
                    }
                    let im = h.draw(&p, cw, ch, [255; 3], [0; 3]);
                    assert_eq!(
                        (im.width() as usize, im.height() as usize),
                        (p.cols * cw, p.rows * p.lines.len() * ch)
                    );
                    assert!(im.pixels().all(|p| p.0[3] == 255));
                }
            }
        }
        assert!(
            h.plan("日本語", 1, 80, 20, 45).is_none(),
            "uncovered glyphs must fall back to text"
        );
    }

    #[test]
    fn heading_has_ink() {
        let h = Heads::new(None).unwrap();
        let p = h.plan("Hello", 1, 80, 20, 45).unwrap();
        let im = h.draw(&p, 20, 45, [255; 3], [0; 3]);
        let lit = im.pixels().filter(|p| p.0[0] > 128).count();
        assert!(lit > 500, "{lit} lit pixels");
    }

    #[test]
    fn fitting() {
        // 300x100 CSS px at 45 px rows: about 2x, within 80 columns of 20 px.
        let (_, _, cols, rows) = fit(300, 100, 1.0, 80, 20, 45);
        assert_eq!((cols, rows), (31, 5));
        let (dw, _, cols, _) = fit(6000, 100, 1.0, 10, 20, 45);
        assert!(dw <= 200 && cols <= 10);
    }

    #[test]
    fn upload_chunks() {
        let im = Img {
            id: 9,
            sent: Cell::new(false),
            render: Box::new(|| solid(300, 300, [1, 2, 3])),
        };
        let mut b = Vec::new();
        im.transmit(&mut b);
        let s = String::from_utf8(b).unwrap();
        assert!(s.starts_with("\x1b_Ga=t,q=2,f=32,o=z,i=9,s=300,v=300,m="));
        assert!(s.ends_with("\x1b\\") && im.sent.get());
    }
}
