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
    /// Key bindings per mode, replacing the defaults of the actions named.
    #[serde(default)]
    pub keys: crate::keys::KeyConfig,
    #[serde(default, alias = "colors")]
    pub colours: Colours,
}

/// Colours of comments, as `#rrggbb`.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Colours {
    /// Behind commented text.
    pub highlight: Option<String>,
    /// Comment bands.
    pub band: Option<String>,
}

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
    use crate::keys::{EDIT, LIST, PAGE, config_section};
    let hexs = |c: [u8; 3]| format!("\"#{:02x}{:02x}{:02x}\"", c[0], c[1], c[2]);
    let path = default_path().map_or("~/.config/mog/config.toml".into(), |p| {
        match (home(), p.strip_prefix(home().unwrap_or_default())) {
            (Some(_), Ok(rest)) => format!("~/{}", rest.display()),
            _ => p.display().to_string(),
        }
    });
    format!(
        r#"# mog settings, read from {path}
# (or the file given with --config). Every line here is commented out:
# uncomment and change what you want. Command-line options win.

# theme = "term"         # Mermaid theme: term (the terminal's colours), auto, or a Mermaid theme such as forest
# font = "~/Library/Fonts/Inter-Bold.ttf"  # heading font, TTF, OTF or TTC; relative paths start here [default: Go Bold]
# images = true          # false shows text only
# pane = "right"         # always open in a Rex pane: right, left, above, below or tab; ignored outside Rex
# width = 90             # a new pane's width in columns, when it opens right or left
# height = 20            # a new pane's height in rows, when it opens above or below
# size = 50              # or its share of the split, in percent, where width or height is not set
# reuse = true           # show files in the mog pane already open in the Rex tab
# centre = true          # centre pictures, diagrams and tables; c toggles it

[colours]
# highlight = {hl}  # behind commented text
# band = {band}       # comment bands

# Keys, per mode. An action given here loses its default keys, and a key
# bound here is taken from any other action that had it. One key or a list;
# [] unbinds the action. G is Shift+g, Cmd+S is Cmd+Shift+s; "g g" is a
# sequence. Syntax: https://github.com/rhysd/keybinds-rs/blob/main/doc/binding_syntax.md

{page}
{list}
{edit}"#,
        hl = hexs(crate::pager::HIGHLIGHT),
        band = hexs(crate::pager::HIGHLIGHT_DARK),
        page = config_section("page", PAGE),
        list = config_section("list", LIST),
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
        for (name, v) in [
            ("highlight", &c.colours.highlight),
            ("band", &c.colours.band),
        ] {
            if let Some(v) = v {
                hex(v).map_err(|e| format!("colours.{name}: {e}"))?;
            }
        }
        Ok(())
    };
    check().map_err(|e| format!("{}: {e}", path.display()))?;
    if let Some(font) = c.font.take() {
        c.font = Some(resolve(&font, path.parent().unwrap_or(Path::new("."))));
    }
    Ok(c)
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
        assert_eq!(
            hex(c.colours.highlight.as_deref().unwrap()),
            Ok([0xff, 0xdd, 0x22])
        );
        assert_eq!(hex("aa8700"), Ok([0xaa, 0x87, 0]));
        assert!(hex("#ffd62").is_err() && hex("#gggggg").is_err());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("c.toml");
        std::fs::write(&path, "[colours]\nband = \"blue\"\n").unwrap();
        let e = load(Some(&path)).unwrap_err();
        assert!(
            e.ends_with("colours.band: \"blue\" is not a colour like \"#ffd628\""),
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
        assert!(c.theme.is_none() && c.keys.page.is_empty() && c.colours.highlight.is_none());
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
        assert_eq!(c.centre, Some(true));
        assert_eq!(
            hex(c.colours.band.as_deref().unwrap()),
            Ok(crate::pager::HIGHLIGHT_DARK)
        );
        let keys = crate::keys::Keys::new(&c.keys).unwrap();
        assert_eq!(
            keys.page.first(crate::keys::Act::Annotate).as_deref(),
            Some("a")
        );
        assert!(s.contains("# send-comments = \"S\""), "{s}");
    }

    #[test]
    fn missing_files() {
        assert!(load(Some(Path::new("/nonexistent/mog.toml"))).is_err());
    }
}
