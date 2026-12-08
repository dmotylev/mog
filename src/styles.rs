//! How mog marks things on the page, set in the config's `[styles]` in
//! Git's colour syntax: effects, then a text colour and a background, as
//! in `"bold white red"` or `"ul #0000ee"`. A lone `#rrggbb` is a tint: a
//! background mixed into the terminal's own, as the defaults are.

use std::io::Write;

use anstyle::{Ansi256Color, AnsiColor, Color, Effects, RgbColor};

/// One thing's look.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Paint {
    /// A background mixed into the terminal's, as a highlighter over
    /// paper: so much of it on a light background, and on a dark one.
    /// Where the terminal's background is unknown, `fallback` is drawn,
    /// or else the colour itself.
    Tint {
        rgb: [u8; 3],
        light: u32,
        dark: u32,
        fallback: Option<&'static str>,
    },
    /// Colours and effects as given.
    Exact(anstyle::Style),
}

/// Every style mog draws with.
#[derive(Clone, Debug, PartialEq)]
pub struct Styles {
    pub highlight: Paint,
    pub band: Paint,
    pub editing: Paint,
    pub found: Paint,
    pub current: Paint,
    pub added: Paint,
    pub removed: Paint,
    pub selection: Paint,
}

/// The names in the config, what each is for, and its default as written
/// there.
pub const NAMES: [(&str, &str, &str); 8] = [
    ("highlight", "behind annotated text", "#ffd628"),
    ("band", "annotation bands", "#aa8700"),
    (
        "editing",
        "the text of the annotation being written",
        "bold brightwhite red",
    ),
    ("match", "search matches", "black yellow"),
    (
        "current",
        "the current search match",
        "bold brightwhite red",
    ),
    ("added", "new since you last read the file", "#3cc85a"),
    (
        "removed",
        "gone since you last read it; always struck through",
        "#e64646",
    ),
    ("selection", "the mouse selection", "reverse"),
];

fn tint(rgb: [u8; 3], light: u32, dark: u32, fallback: &'static str) -> Paint {
    Paint::Tint {
        rgb,
        light,
        dark,
        fallback: Some(fallback),
    }
}

impl Default for Styles {
    fn default() -> Styles {
        let exact = |s: &str| Paint::Exact(git(s).expect("a valid default"));
        Styles {
            highlight: tint([255, 214, 40], 60, 34, ";30;103"),
            band: tint([170, 135, 0], 30, 30, ";100"),
            editing: exact(NAMES[2].2),
            found: exact(NAMES[3].2),
            current: exact(NAMES[4].2),
            added: tint([60, 200, 90], 32, 26, ";30;102"),
            removed: tint([230, 70, 70], 32, 26, ";30;101"),
            selection: exact(NAMES[7].2),
        }
    }
}

impl Styles {
    /// The defaults with `set` (name, value) in their place.
    pub fn new<'a>(set: impl IntoIterator<Item = (&'a str, &'a str)>) -> Result<Styles, String> {
        let mut st = Styles::default();
        for (name, value) in set {
            let old = match name {
                "highlight" => &mut st.highlight,
                "band" => &mut st.band,
                "editing" => &mut st.editing,
                "match" => &mut st.found,
                "current" => &mut st.current,
                "added" => &mut st.added,
                "removed" => &mut st.removed,
                "selection" => &mut st.selection,
                _ => return Err(format!("no style {name:?}")),
            };
            *old = parse(value, *old).map_err(|e| format!("{name}: {e}"))?;
        }
        Ok(st)
    }
}

/// `s` in Git's colour syntax; a lone colour such as `#ffd628` is a tint
/// as strong as `was`, if that was one.
pub fn parse(s: &str, was: Paint) -> Result<Paint, String> {
    let t = s.trim();
    if !t.contains(char::is_whitespace)
        && t.starts_with('#')
        && let Ok(rgb) = crate::config::hex(t)
    {
        // As strong as the default, and drawn as it is, if the same colour,
        // where the terminal's background is unknown.
        let (light, dark, fallback) = match was {
            Paint::Tint {
                light,
                dark,
                fallback,
                rgb: was,
            } => (light, dark, fallback.filter(|_| was == rgb)),
            Paint::Exact(_) => (60, 34, None),
        };
        return Ok(Paint::Tint {
            rgb,
            light,
            dark,
            fallback,
        });
    }
    git(t)
        .map(Paint::Exact)
        .map_err(|e| format!("{s:?} is not a style like \"bold white red\" or \"#ffd628\": {e}"))
}

/// Git's colour syntax, with its bright colours such as `brightred`, which
/// anstyle_git does not know.
fn git(s: &str) -> Result<anstyle::Style, anstyle_git::Error> {
    let effect = |w: &str| {
        let w = w.strip_prefix("no").unwrap_or(w);
        let w = w.strip_prefix('-').unwrap_or(w);
        ["bold", "dim", "italic", "ul", "blink", "reverse", "strike"].contains(&w)
    };
    let mut bright = [false; 2];
    let mut slot = 0;
    let mut words = Vec::new();
    for w in s.split_whitespace() {
        let low = w.to_lowercase();
        if effect(&low) {
            words.push(low);
            continue;
        }
        match low.strip_prefix("bright") {
            Some(base) if !base.is_empty() => {
                if let Some(b) = bright.get_mut(slot) {
                    *b = true;
                }
                words.push(base.to_string());
            }
            _ => words.push(low),
        }
        slot += 1;
    }
    let mut st = anstyle_git::parse(&words.join(" "))?;
    let up = |c: Option<Color>| match c {
        Some(Color::Ansi(a)) => Some(Color::Ansi(a.bright(true))),
        c => c,
    };
    if bright[0] {
        st = st.fg_color(up(st.get_fg_color()));
    }
    if bright[1] {
        st = st.bg_color(up(st.get_bg_color()));
    }
    Ok(st)
}

impl Paint {
    /// Adds this paint's SGR parameters, each after a `;`, to `b`, over a
    /// terminal background `bg`, if known.
    pub fn sgr(&self, b: &mut Vec<u8>, bg: Option<[u8; 3]>) {
        match *self {
            Paint::Tint {
                rgb,
                light,
                dark,
                fallback,
            } => match (bg, fallback) {
                (Some(bg), _) => {
                    let p = if crate::raster::dark(bg) { dark } else { light };
                    let m = |k: usize| (bg[k] as u32 * (100 - p) + rgb[k] as u32 * p + 50) / 100;
                    let _ = write!(b, ";48;2;{};{};{}", m(0), m(1), m(2));
                }
                (None, Some(f)) => b.extend_from_slice(f.as_bytes()),
                (None, None) => {
                    let _ = write!(b, ";48;2;{};{};{}", rgb[0], rgb[1], rgb[2]);
                }
            },
            Paint::Exact(st) => {
                let e = st.get_effects();
                for (on, code) in [
                    (Effects::BOLD, ";1"),
                    (Effects::DIMMED, ";2"),
                    (Effects::ITALIC, ";3"),
                    (Effects::UNDERLINE, ";4"),
                    (Effects::BLINK, ";5"),
                    (Effects::INVERT, ";7"),
                    (Effects::HIDDEN, ";8"),
                    (Effects::STRIKETHROUGH, ";9"),
                ] {
                    if e.contains(on) {
                        b.extend_from_slice(code.as_bytes());
                    }
                }
                if let Some(c) = st.get_fg_color() {
                    colour(b, c, false);
                }
                if let Some(c) = st.get_bg_color() {
                    colour(b, c, true);
                }
            }
        }
    }
}

fn colour(b: &mut Vec<u8>, c: Color, bg: bool) {
    let base = if bg { 40 } else { 30 };
    let _ = match c {
        Color::Ansi(a) => {
            let n = ansi_index(a);
            if n < 8 {
                write!(b, ";{}", base + n)
            } else {
                write!(b, ";{}", base + 60 + n - 8)
            }
        }
        Color::Ansi256(Ansi256Color(n)) => write!(b, ";{};5;{n}", base + 8),
        Color::Rgb(RgbColor(r, g, bl)) => write!(b, ";{};2;{r};{g};{bl}", base + 8),
    };
}

fn ansi_index(a: AnsiColor) -> u8 {
    use AnsiColor::*;
    match a {
        Black => 0,
        Red => 1,
        Green => 2,
        Yellow => 3,
        Blue => 4,
        Magenta => 5,
        Cyan => 6,
        White => 7,
        BrightBlack => 8,
        BrightRed => 9,
        BrightGreen => 10,
        BrightYellow => 11,
        BrightBlue => 12,
        BrightMagenta => 13,
        BrightCyan => 14,
        BrightWhite => 15,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sgr(p: Paint, bg: Option<[u8; 3]>) -> String {
        let mut b = Vec::new();
        p.sgr(&mut b, bg);
        String::from_utf8(b).unwrap()
    }

    #[test]
    fn defaults_draw_as_before() {
        let st = Styles::default();
        assert_eq!(sgr(st.current, None), ";1;97;41");
        assert_eq!(sgr(st.found, None), ";30;43");
        assert_eq!(sgr(st.selection, None), ";7");
        assert_eq!(sgr(st.highlight, None), ";30;103");
        // 60% highlighter yellow over white paper.
        assert_eq!(sgr(st.highlight, Some([255; 3])), ";48;2;255;230;126");
    }

    #[test]
    fn set_in_git_syntax() {
        let st = Styles::new([
            ("highlight", "#fd2"),
            ("current", "ul #ffffff 208"),
            ("selection", "italic reverse"),
        ])
        .unwrap();
        // A lone colour is a tint, as strong as the default.
        assert_eq!(sgr(st.highlight, Some([0; 3])), ";48;2;87;75;12");
        assert_eq!(sgr(st.highlight, None), ";48;2;255;221;34");
        assert_eq!(sgr(st.current, None), ";4;38;2;255;255;255;48;5;208");
        assert_eq!(sgr(st.selection, None), ";3;7");
        assert!(Styles::new([("glow", "red")]).is_err());
        let e = Styles::new([("band", "bold blurple")]).unwrap_err();
        assert!(
            e.starts_with("band: \"bold blurple\" is not a style"),
            "{e}"
        );
    }
}
