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

#[cfg(test)]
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
    /// Terminal rows the whole heading takes.
    pub rows: usize,
    pub cols: usize,
    size: f32,
    /// Pixel height of one line of heading.
    line_h: f32,
    /// Pixels above the first line, to centre the lines in `rows`.
    top: f32,
}

impl HeadLayout {
    /// The row each line of the heading starts in, for the text under it.
    pub fn line_rows(&self, ch: usize) -> Vec<usize> {
        (0..self.lines.len())
            .map(|i| ((self.top + i as f32 * self.line_h) / ch as f32).round() as usize)
            .map(|r| r.min(self.rows - 1))
            .collect()
    }
}

/// Heading size relative to the terminal's text. Each step is about 1.3 to
/// 1.4 times the one below; H4 and lower stay text.
pub fn head_scale(level: u8) -> f32 {
    match level {
        1 => 2.25,
        2 => 1.6,
        _ => 1.25,
    }
}

/// The terminal font's em in pixels, from its cell width: monospaced
/// fonts advance about 0.6 em.
fn text_em(cw: usize) -> f32 {
    cw as f32 / 0.6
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
        // `size` is pixels per em. ab_glyph scales by ascent - descent, and
        // its pt_to_px_scale also multiplies by 96/72, which would draw every
        // heading a third too big.
        let em = self.font.units_per_em().unwrap_or(1.0);
        PxScale::from(size * self.font.height_unscaled() / em)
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
        let size = (text_em(cw) * head_scale(level)).round();
        // Lines at 1.2 em, at least a row apart so each has its own text row.
        let line_h = (size * 1.2).max(ch as f32);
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
        let height = line_h * lines.len() as f32;
        let rows = (height / ch as f32).ceil() as usize;
        Some(HeadLayout {
            top: (rows as f32 * ch as f32 - height) / 2.0,
            lines,
            rows,
            cols,
            size,
            line_h,
        })
    }

    /// Draws the heading in `fg` on a transparent background, so that the
    /// terminal's own background shows around the letters.
    pub fn draw(&self, p: &HeadLayout, cw: usize, ch: usize, fg: Rgb) -> RgbaImage {
        let line_h = p.line_h;
        let mut im = RgbaImage::new((p.cols * cw) as u32, (p.rows * ch) as u32);
        let f = self.font.as_scaled(self.scale(p.size));
        let pad = (line_h - (f.ascent() - f.descent())) / 2.0;
        for (i, ln) in p.lines.iter().enumerate() {
            let base = p.top + i as f32 * line_h + pad + f.ascent();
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
                    // Coverage is the alpha; overlapping glyphs keep the most.
                    let d = im.get_pixel_mut(px as u32, py as u32);
                    let a = (cov.clamp(0.0, 1.0) * 255.0).round() as u8;
                    *d = Rgba([fg[0], fg[1], fg[2], d.0[3].max(a)]);
                });
            }
        }
        im
    }
}

/// Device pixels per CSS pixel in rendered diagrams.
pub const MERMAID_SCALE: f32 = 3.0;
/// CSS pixels of a picture shown per terminal row.
pub const CSS_PER_ROW: f64 = 22.0;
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
/// `src` drawn at `dw` x `dh` in a transparent `w` x `h` box.
pub fn scaled(src: &RgbaImage, dw: u32, dh: u32, w: u32, h: u32) -> RgbaImage {
    let mut im = RgbaImage::new(w, h);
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
                for level in 1..=3 {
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
                    let im = h.draw(&p, cw, ch, [255; 3]);
                    assert_eq!(
                        (im.width() as usize, im.height() as usize),
                        (p.cols * cw, p.rows * ch)
                    );
                    assert!(
                        im.pixels().all(|p| p.0[3] == 0 || p.0[..3] == [255; 3]),
                        "drawn pixels are the text colour"
                    );
                    assert_eq!(im.get_pixel(0, 0).0[3], 0, "the background is transparent");
                    let mut bottom = im.rows().next_back().unwrap();
                    assert!(
                        bottom.all(|px| px.0[3] == 0),
                        "glyphs reach the bottom edge, so they are clipped"
                    );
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
        let im = h.draw(&p, 20, 45, [255; 3]);
        let lit = im.pixels().filter(|p| p.0[3] > 128).count();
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
