//! Syntax colours for code blocks, in the terminal's own palette.

use std::sync::LazyLock;

use two_face::re_exports::syntect::easy::HighlightLines;
use two_face::re_exports::syntect::highlighting::{Color, FontStyle, Theme};
use two_face::re_exports::syntect::parsing::SyntaxSet;
use two_face::theme::EmbeddedThemeName;

use crate::layout::{Cell, Style, cells};

static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(two_face::syntax::extra_newlines);
/// bat's "ansi" theme names palette entries rather than RGB colours, so code
/// takes on the terminal's colour scheme.
static THEME: LazyLock<Theme> = LazyLock::new(|| {
    two_face::theme::extra()
        .get(EmbeddedThemeName::Ansi)
        .clone()
});

/// Styled cells for each line of `code`, or `None` when `lang` is unknown.
pub fn highlight(code: &str, lang: &str) -> Option<Vec<Vec<Cell>>> {
    if lang.is_empty() {
        return None;
    }
    let syntax = SYNTAXES.find_syntax_by_token(lang)?;
    let mut h = HighlightLines::new(syntax, &THEME);
    let mut out = Vec::new();
    for line in code.trim_end_matches('\n').split('\n') {
        let with_newline = format!("{line}\n");
        let ranges = h.highlight_line(&with_newline, &SYNTAXES).ok()?;
        let mut cs = Vec::new();
        for (st, text) in ranges {
            let style = Style {
                code: true,
                fg: palette(st.foreground),
                bold: st.font_style.contains(FontStyle::BOLD),
                italic: st.font_style.contains(FontStyle::ITALIC),
                under: st.font_style.contains(FontStyle::UNDERLINE),
                ..Style::default()
            };
            cs.extend(cells(text.trim_end_matches('\n'), &style));
        }
        out.push(cs);
    }
    Some(out)
}

/// The palette index bat's encoding names: alpha 0 means "palette entry r",
/// alpha 1 the default colour.
fn palette(c: Color) -> Option<u8> {
    (c.a == 0).then_some(c.r)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages() {
        for lang in ["rust", "python", "go", "fish", "zsh", "sh", "bash"] {
            let lines = highlight("x = 1\n", lang).unwrap_or_else(|| panic!("{lang} unknown"));
            assert_eq!(lines.len(), 1);
        }
        let rust = highlight("fn main() {}\n", "rust").unwrap();
        assert!(
            rust[0].iter().any(|c| c.st.fg.is_some()),
            "keywords are coloured"
        );
        assert!(rust[0].iter().all(|c| c.st.code));
        assert!(highlight("x", "no-such-language").is_none());
    }
}
