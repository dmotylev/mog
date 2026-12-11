//! Settings from `~/.config/mog/config.toml`.

use std::path::{Path, PathBuf};

use serde::Deserialize;

/// Every key is optional; command-line flags win.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Config {
    /// Mermaid theme.
    pub theme: Option<String>,
    /// Heading font file; `~/` and paths relative to the config file work.
    pub font: Option<PathBuf>,
    /// Draw pictures; false gives text only.
    pub images: Option<bool>,
    /// Fetch pictures from https addresses; true unless set.
    pub remote_images: Option<bool>,
    /// Start again as the new mog when it is installed; false unless set.
    pub restart_on_upgrade: Option<bool>,
    /// Open in a new Rex pane: right, left, above, below, tab or off.
    pub pane: Option<crate::Pane>,
    /// A new pane's share of the split, in percent.
    pub size: Option<u8>,
    /// A new pane's width in columns, beside, and height in rows, above or
    /// below; they win over `size`.
    pub width: Option<u16>,
    pub height: Option<u16>,
    /// Show files in a mog pane already open in the Rex tab, instead of a
    /// new pane each; true unless set.
    pub reuse: Option<bool>,
    /// Centre pictures, diagrams and tables in the pane; true unless set. `c`
    /// toggles it.
    pub centre: Option<bool>,
    /// How large a picture opens in the viewer: 1 is its natural size,
    /// where its text is as large as the terminal's.
    pub viewer_zoom: Option<f64>,
    /// Key bindings per mode, replacing the defaults of the actions named.
    #[serde(default)]
    pub keys: crate::keys::KeyConfig,
    /// How marked text looks, by name, in Git's colour syntax; see
    /// `crate::styles`. `[colours]` is its old name.
    #[serde(default, alias = "colours", alias = "colors")]
    pub styles: std::collections::BTreeMap<String, String>,
    /// The mark in the bottom left corner for each mode.
    #[serde(default)]
    pub marks: Marks,
}

/// What shows the mode in the bottom left corner: one cell, or nothing.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Marks {
    pub normal: Option<String>,
    pub insert: Option<String>,
    pub visual: Option<String>,
}

impl Marks {
    /// Normal, insert and visual, with the defaults where none is set.
    pub fn resolve(&self) -> Result<[String; 3], String> {
        let mut out = [const { String::new() }; 3];
        for (i, (name, set)) in [
            ("normal", &self.normal),
            ("insert", &self.insert),
            ("visual", &self.visual),
        ]
        .into_iter()
        .enumerate()
        {
            let m = set.clone().unwrap_or_else(|| MARK.into());
            if unicode_width::UnicodeWidthStr::width(m.as_str()) > 1 {
                return Err(format!(
                    "marks: {name} = {m:?} is wider than one cell; use one character, or \"\" for none"
                ));
            }
            out[i] = m;
        }
        Ok(out)
    }
}

/// The default mark: a dot, its colour telling the mode.
pub const MARK: &str = "●";

/// `#rrggbb`, `rrggbb` or `#rgb` as red, green and blue.
pub fn hex(s: &str) -> Result<[u8; 3], String> {
    let h = s.strip_prefix('#').unwrap_or(s);
    let wide: String = match h.len() {
        3 => h.chars().flat_map(|c| [c, c]).collect(),
        6 => h.to_string(),
        _ => return Err(format!("{s:?} is not a colour like \"#ffd628\"")),
    };
    let byte = |i: usize| {
        u8::from_str_radix(&wide[i..i + 2], 16)
            .map_err(|_| format!("{s:?} is not a colour like \"#ffd628\""))
    };
    Ok([byte(0)?, byte(2)?, byte(4)?])
}

/// A complete config file with every setting commented out at its
/// default, for `mog --print-config`.
pub fn sample() -> String {
    use crate::keys::{BAND, EDIT, LIST, PAGE, config_section};
    let styles = || {
        let w = crate::styles::NAMES
            .iter()
            .map(|(n, _, v)| n.len() + v.len())
            .max()
            .unwrap_or(0);
        crate::styles::NAMES
            .iter()
            .map(|(name, what, value)| {
                let pad = w - name.len() - value.len();
                format!("# {name} = \"{value}\"{}  # {what}\n", " ".repeat(pad))
            })
            .collect::<String>()
            .trim_end()
            .to_string()
    };
    let path = default_path().map_or("~/.config/mog/config.toml".into(), |p| {
        match (home(), p.strip_prefix(home().unwrap_or_default())) {
            (Some(_), Ok(rest)) => format!("~/{}", rest.display()),
            _ => p.display().to_string(),
        }
    });
    format!(
        r##"# mog settings, read from {path}
# (or the file given with --config). Every line here is commented out:
# uncomment and change what you want. Command-line options win.

# theme = "term"         # Mermaid theme: term (the terminal's colours), auto, or a Mermaid theme such as forest
# font = "~/Library/Fonts/Inter-Bold.ttf"  # heading font, TTF, OTF or TTC; relative paths start here [default: Go Bold]
# images = true          # false shows text only
# remote-images = true   # fetch pictures from https addresses, in the background; false never does
# restart-on-upgrade = false  # when a newer mog release, signed by its maintainer, is installed, start again as it, keeping files, views and annotations
# pane = "right"         # always open in a Rex pane: right, left, above, below or tab; ignored outside Rex
# width = 90             # a new pane's width in columns, when it opens right or left
# height = 20            # a new pane's height in rows, when it opens above or below
# size = 50              # or its share of the split, in percent, where width or height is not set
# reuse = true           # show files in the mog pane already open in the Rex tab
# centre = true          # centre pictures, diagrams and tables; c toggles it
# viewer-zoom = 1        # how large a clicked picture opens: 1 has its text as large as the terminal's

[styles]
# How marked text looks, in Git's colour syntax: effects (bold, dim,
# italic, ul, blink, reverse, strike), then a text colour and a background,
# each a name (red, brightred, normal for none), a number from 0 to 255 or
# #rrggbb, as in "bold white red" or "ul #0000ee"; "normal yellow" is a
# background only. A lone "#rrggbb" is a tint: a background mixed into your
# terminal's own, as the defaults are. A lone name, as in Git, colours text.
# A #rrggbb text colour with no background is darkened or lightened as much
# as it needs to read on the terminal's background, keeping its hue.
{styles}

[marks]
# The mark in the bottom left corner for each mode, in its mode-... style:
# one character, or "" for none. Typing a search shows no mark.
# normal = "●"
# insert = "●"
# visual = "●"

# Keys, per mode. An action given here loses its default keys, and a key
# bound here is taken from any other action that had it. One key or a list;
# [] unbinds the action. G is Shift+g, Cmd+S is Cmd+Shift+s; "g g" is a
# sequence. Syntax: https://github.com/rhysd/keybinds-rs/blob/main/doc/binding_syntax.md

{page}
{list}
{band}
{edit}"##,
        styles = styles(),
        page = config_section("page", PAGE),
        list = config_section("list", LIST),
        band = config_section("band", BAND),
        edit = config_section("edit", EDIT),
    )
}

pub fn default_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| home().map(|h| h.join(".config")))?;
    Some(base.join("mog").join("config.toml"))
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// Reads `explicit`, which must exist, or else the default file, if any.
pub fn load(explicit: Option<&Path>) -> Result<Config, String> {
    let (path, required) = match explicit {
        Some(p) => (p.to_path_buf(), true),
        None => match default_path() {
            Some(p) => (p, false),
            None => return Ok(Config::default()),
        },
    };
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if !required && e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Config::default());
        }
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let mut c: Config = parse(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    // Find mistakes now, before a pane opens.
    let check = || -> Result<(), String> {
        crate::keys::Keys::new(&c.keys)?;
        if let Some(pct) = c.size
            && !(10..=90).contains(&pct)
        {
            return Err(format!("size: {pct} is not a percent from 10 to 90"));
        }
        c.paints()?;
        Ok(())
    };
    check().map_err(|e| format!("{}: {e}", path.display()))?;
    if let Some(font) = c.font.take() {
        c.font = Some(resolve(&font, path.parent().unwrap_or(Path::new("."))));
    }
    Ok(c)
}

impl Config {
    /// The styles, with the ones set here in place of the defaults.
    pub fn paints(&self) -> Result<crate::styles::Styles, String> {
        crate::styles::Styles::new(self.styles.iter().map(|(k, v)| (k.as_str(), v.as_str())))
            .map_err(|e| format!("styles.{e}"))
    }
}

fn parse(text: &str) -> Result<Config, String> {
    toml::from_str(text).map_err(|e| e.message().to_string())
}

fn resolve(p: &Path, dir: &Path) -> PathBuf {
    if let (Ok(rest), Some(h)) = (p.strip_prefix("~"), home()) {
        return h.join(rest);
    }
    dir.join(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parsing() {
        let c = parse("theme = \"forest\"\nimages = false\n").unwrap();
        assert_eq!(
            (c.theme.as_deref(), c.images),
            (Some("forest"), Some(false))
        );
        assert!(parse("colour = 1").is_err(), "unknown keys are errors");
        assert_eq!(
            resolve(Path::new("f.ttf"), Path::new("/c")),
            Path::new("/c/f.ttf")
        );
        assert_eq!(
            resolve(Path::new("/f.ttf"), Path::new("/c")),
            Path::new("/f.ttf")
        );
    }

    #[test]
    fn keys_and_colours() {
        let c = parse("[keys.page]\nquit = \"Q\"\n[colors]\nhighlight = \"#fd2\"\n").unwrap();
        assert!(c.keys.page.contains_key("quit"));
        // The old [colours] and [colors] still work.
        assert_eq!(c.styles["highlight"], "#fd2");
        assert!(c.paints().is_ok());
        assert_eq!(hex("aa8700"), Ok([0xaa, 0x87, 0]));
        assert!(hex("#ffd62").is_err() && hex("#gggggg").is_err());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("c.toml");
        std::fs::write(&path, "[styles]\nband = \"bold blurple\"\n").unwrap();
        let e = load(Some(&path)).unwrap_err();
        assert!(
            e.contains("styles.band: \"bold blurple\" is not a style"),
            "{e}"
        );
        std::fs::write(&path, "[keys.page]\nfly = \"f\"\n").unwrap();
        assert!(
            load(Some(&path))
                .unwrap_err()
                .contains("keys.page: no action \"fly\"")
        );
    }

    #[test]
    fn the_sample_is_a_valid_config_that_changes_nothing() {
        let s = sample();
        let c = parse(&s).unwrap();
        assert!(c.theme.is_none() && c.keys.page.is_empty() && c.styles.is_empty());
        // Uncommented, every line is valid too, and gives the defaults.
        let open: String = s
            .lines()
            .map(|l| match l.strip_prefix("# ") {
                Some(rest) if rest.contains(" = ") && !rest.starts_with("font") => rest,
                _ => l,
            })
            .map(|l| format!("{l}\n"))
            .collect();
        let c = parse(&open).unwrap();
        // Every setting is in it: one left out stays None. The font is
        // left commented, as its example file may not exist.
        let all = format!("{c:?}").replace("font: None", "");
        assert!(
            !all.contains("None"),
            "a setting missing from the sample: {all}"
        );
        assert_eq!(c.centre, Some(true));
        assert_eq!(c.remote_images, Some(true));
        assert_eq!(c.styles.len(), crate::styles::NAMES.len());
        assert_eq!(c.paints(), Ok(crate::styles::Styles::default()));
        let keys = crate::keys::Keys::new(&c.keys).unwrap();
        assert_eq!(
            keys.page.first(crate::keys::Act::Annotate).as_deref(),
            Some("a")
        );
        assert!(s.contains("# send-annotations = \"Ctrl+S\""), "{s}");
    }

    #[test]
    fn marks_are_one_cell_or_none() {
        let c = parse("[marks]\nnormal = \"▖\"\ninsert = \"\"\n").unwrap();
        assert_eq!(c.marks.resolve().unwrap(), ["▖", "", MARK]);
        let c = parse("[marks]\nvisual = \"VI\"\n").unwrap();
        assert!(c.marks.resolve().unwrap_err().contains("visual"));
        assert!(parse("[marks]\ncommand = \"c\"\n").is_err());
    }

    #[test]
    fn missing_files() {
        assert!(load(Some(Path::new("/nonexistent/mog.toml"))).is_err());
    }
}
