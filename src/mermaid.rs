//! Mermaid diagrams, rendered in-process by merman, and their themes.

use std::time::Duration;

use image::RgbaImage;
use merman::svg::export::RasterOptions;
use merman::{
    MermaidEngine, OperationControl, PngRequest, RenderOutput, RenderRequest, Renderer,
    SourcePresentationConfig,
};
use serde_json::{Value, json};

use crate::raster::{MERMAID_SCALE, Rgb, dark, hex};

/// The Mermaid look for one set of terminal colours.
///
/// - `term`: Mermaid's base theme, coloured from the terminal's text and background
/// - `auto`: Mermaid's dark or default theme, picked by background brightness
/// - other names are passed to Mermaid as they are
#[derive(Clone, Debug)]
pub struct Theme {
    pub name: String,
    pub fg: Rgb,
    pub bg: Rgb,
    pub fg_ok: bool,
}

pub fn valid_theme(s: &str) -> Result<(), String> {
    let mut chars = s.chars();
    let ok = chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if ok {
        Ok(())
    } else {
        Err(format!("bad theme {s:?}"))
    }
}

impl Theme {
    /// The Mermaid site configuration for this theme.
    pub fn config(&self) -> Value {
        let mut c = match self.name.as_str() {
            "term" if self.fg_ok => term_config(self.fg, self.bg),
            "term" | "auto" => json!({"theme": if dark(self.bg) { "dark" } else { "default" }}),
            name => json!({"theme": name}),
        };
        // Mermaid's soft shadows look smudged at terminal sizes.
        c["themeVariables"]["dropShadow"] = json!("none");
        c
    }

    /// Identifies the rendered output, so it changes with the colours only
    /// when the theme uses them.
    pub fn key(&self) -> String {
        format!("{}\n{}", hex(self.bg), self.config())
    }
}

/// Returns `a` with `p` percent of `b`.
pub fn mix(a: Rgb, b: Rgb, p: u32) -> String {
    let m = |x: u8, y: u8| ((x as u32 * (100 - p) + y as u32 * p + 50) / 100) as u8;
    hex([m(a[0], b[0]), m(a[1], b[1]), m(a[2], b[2])])
}

fn term_config(fg: Rgb, bg: Rgb) -> Value {
    json!({"theme": "base", "themeVariables": {
        "darkMode": dark(bg),
        "background": hex(bg),
        "fontSize": "16px",

        "primaryColor": mix(bg, fg, 12),
        "primaryTextColor": hex(fg),
        "primaryBorderColor": mix(bg, fg, 55),
        "secondaryColor": mix(bg, fg, 20),
        "tertiaryColor": mix(bg, fg, 6),
        "lineColor": mix(bg, fg, 75),
        "textColor": hex(fg),
        "titleColor": hex(fg),

        "mainBkg": mix(bg, fg, 12),
        "nodeBorder": mix(bg, fg, 55),
        "nodeTextColor": hex(fg),
        "edgeLabelBackground": hex(bg),
        "clusterBkg": mix(bg, fg, 6),
        "clusterBorder": mix(bg, fg, 35),
        "noteBkgColor": mix(bg, fg, 20),
        "noteTextColor": hex(fg),
        "noteBorderColor": mix(bg, fg, 45),
    }})
}

const MAX_SOURCE: usize = 256 << 10;

/// Renders `src` at `MERMAID_SCALE` device pixels per CSS pixel.
pub fn render(src: &str, theme: &Theme) -> Result<RgbaImage, String> {
    render_at(src, theme, MERMAID_SCALE)
}

/// Renders `src` at `scale` device pixels per CSS pixel.
pub fn render_at(src: &str, theme: &Theme, scale: f32) -> Result<RgbaImage, String> {
    if src.len() > MAX_SOURCE {
        return Err("diagram source too large".into());
    }
    let engine =
        MermaidEngine::new().with_site_config(SourcePresentationConfig::from_value(theme.config()));
    let renderer = Renderer::new().with_presentation_engine(engine);
    let request = RenderRequest::png(
        src,
        OperationControl::new().with_deadline(Duration::from_secs(30)),
        PngRequest {
            svg: Default::default(),
            options: RasterOptions::default()
                .with_scale(scale)
                // Unpainted, so the terminal's background shows through:
                // a translucent window (Rex's Glass style) is not the
                // colour it reports.
                .with_matte("transparent"),
        },
    );
    let out = renderer
        .render(request)
        .map_err(|e| first_line(&e.to_string()))?;
    let RenderOutput::Png(Some(png)) = out else {
        return Err("not a Mermaid diagram".into());
    };
    let img = image::load_from_memory_with_format(png.bytes(), image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    Ok(img.to_rgba8())
}

fn first_line(s: &str) -> String {
    s.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("render failed")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raster::fit;

    const FG: Rgb = [0xd4, 0xcb, 0xe5];
    const BG: Rgb = [0x16, 0x11, 0x21];

    fn theme(name: &str, fg: Rgb, bg: Rgb, fg_ok: bool) -> Theme {
        Theme {
            name: name.into(),
            fg,
            bg,
            fg_ok,
        }
    }

    #[test]
    fn themes() {
        for (t, want, vars) in [
            (theme("term", FG, BG, true), "base", true),
            (theme("term", FG, BG, false), "dark", false),
            (theme("auto", FG, [250; 3], true), "default", false),
            (theme("forest", FG, BG, true), "forest", false),
        ] {
            let c = t.config();
            assert_eq!(c["theme"], want, "{t:?}");
            assert_eq!(
                c["themeVariables"].get("primaryColor").is_some(),
                vars,
                "{t:?}"
            );
            assert_eq!(c["themeVariables"]["dropShadow"], "none");
        }
        assert_eq!(
            theme("forest", FG, BG, true).key(),
            theme("forest", BG, BG, true).key()
        );
        for s in ["-c", "Dark", "../x", ""] {
            assert!(valid_theme(s).is_err(), "accepted {s:?}");
        }
        assert!(valid_theme("neo-dark").is_ok());
        assert_eq!(mix(BG, FG, 50), "#756e83");
    }

    #[test]
    fn renders() {
        let t = theme("term", FG, BG, true);
        let img = render("graph LR\n A[Start] --> B{Ok?} -->|yes| C[Done]\n", &t).unwrap();
        let (dw, dh, cols, rows) = fit(img.width(), img.height(), MERMAID_SCALE, 60, 20, 45);
        assert!(cols <= 60 && dw as usize <= cols * 20 && dh as usize <= rows * 45);
        assert_eq!(
            img.get_pixel(0, 0).0[3],
            0,
            "the terminal's own background shows around the diagram"
        );
        if let Ok(out) = std::env::var("MERMAID_OUT") {
            img.save(out).unwrap();
        }
        let err = render("graph LR\n A[[[ -->", &t).unwrap_err();
        assert!(!err.is_empty());
        assert!(render("just some text", &t).is_err());
    }
}
