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
    /// Show files in a mog pane already open in the Rex tab, instead of a
    /// new pane each; true unless set.
    pub reuse: Option<bool>,
    /// Centre pictures, diagrams and tables in the pane; true unless set. `c`
    /// toggles it.
    pub centre: Option<bool>,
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
    fn missing_files() {
        assert!(load(Some(Path::new("/nonexistent/mog.toml"))).is_err());
    }
}
