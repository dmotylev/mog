//! What each key does, per mode. The tables also make the help screen, so
//! a binding and its description cannot drift apart.

use keybinds::{KeyInput, Keybinds};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Act {
    Down,
    Up,
    HalfDown,
    HalfUp,
    PageDown,
    PageUp,
    Top,
    Bottom,
    Find,
    Next,
    Prev,
    Escape,
    Source,
    Centre,
    Reload,
    Redraw,
    List,
    PrevFile,
    NextFile,
    Close,
    Pop,
    Help,
    Quit,
    // The file list.
    ListNext,
    ListPrev,
    Pick,
    Leave,
}

/// Keys, in the binding syntax of the keybinds crate, what they do, and
/// how the help screen describes it.
pub type Table = &'static [(&'static [&'static str], Act, &'static str)];

pub const PAGE: Table = &[
    (
        &["j", "Down", "Enter", "Ctrl+e", "Ctrl+n"],
        Act::Down,
        "scroll down a line",
    ),
    (
        &["k", "Up", "Ctrl+y", "Ctrl+p"],
        Act::Up,
        "scroll up a line",
    ),
    (&["d", "Ctrl+d"], Act::HalfDown, "scroll down half a page"),
    (&["u", "Ctrl+u"], Act::HalfUp, "scroll up half a page"),
    (
        &["Space", "f", "Ctrl+f", "PageDown"],
        Act::PageDown,
        "scroll down a page",
    ),
    (&["b", "Ctrl+b", "PageUp"], Act::PageUp, "scroll up a page"),
    (&["g g", "Home"], Act::Top, "go to the start"),
    (&["G", "End"], Act::Bottom, "go to the end"),
    (&["/"], Act::Find, "search"),
    (&["n"], Act::Next, "next match"),
    (&["N"], Act::Prev, "previous match"),
    (
        &["Esc"],
        Act::Escape,
        "clear the search highlight and selection",
    ),
    (
        &["s"],
        Act::Source,
        "switch between the page and its Markdown source",
    ),
    (
        &["c"],
        Act::Centre,
        "centre pictures and tables, or align them left",
    ),
    (&["r"], Act::Reload, "reload the file"),
    (&["Ctrl+l"], Act::Redraw, "redraw the screen"),
    (
        &["Tab", "Shift+Tab"],
        Act::List,
        "list open files, starting at the one shown before",
    ),
    (&["["], Act::PrevFile, "previous file"),
    (&["]"], Act::NextFile, "next file"),
    (
        &["x"],
        Act::Close,
        "close the file; closing the last one quits",
    ),
    (&["o"], Act::Pop, "move the file to a pane of its own"),
    (&["?"], Act::Help, "show this help"),
    (&["q", "Z Z", "Ctrl+c"], Act::Quit, "quit"),
];

pub const LIST: Table = &[
    (&["j", "Down", "Ctrl+n"], Act::Down, "move down"),
    (&["k", "Up", "Ctrl+p"], Act::Up, "move up"),
    (&["Tab"], Act::ListNext, "move down, round to the top"),
    (
        &["Shift+Tab"],
        Act::ListPrev,
        "move up, round to the bottom",
    ),
    (&["g g", "Home"], Act::Top, "go to the first file"),
    (&["G", "End"], Act::Bottom, "go to the last file"),
    (&["Enter"], Act::Pick, "show the file"),
    (&["x"], Act::Close, "close the file"),
    (&["o"], Act::Pop, "move the file to a pane of its own"),
    (&["Esc", "q", "Ctrl+c"], Act::Leave, "back to the page"),
];

/// Mouse gestures, for the help screen.
pub const MOUSE: &[(&str, &str)] = &[
    ("drag", "select; letting go copies"),
    ("", "in a table: one cell's text, or whole cells as TSV"),
    ("2 clicks", "copy a table cell, or a header's column"),
    ("3 clicks", "copy a table row"),
];

/// The dispatchers of each mode. Each remembers a key sequence in progress.
pub struct Keys {
    pub page: Keybinds<Act>,
    pub list: Keybinds<Act>,
}

impl Default for Keys {
    fn default() -> Keys {
        Keys {
            page: keymap(PAGE),
            list: keymap(LIST),
        }
    }
}

/// The action for `k`. A key that breaks off a sequence, as `j` after `g`,
/// is taken on its own instead of being lost.
pub fn dispatch(map: &mut Keybinds<Act>, k: KeyInput) -> Option<Act> {
    let was = map.is_ongoing();
    if let Some(a) = map.dispatch(k).copied() {
        return Some(a);
    }
    if was && !map.is_ongoing() {
        return map.dispatch(k).copied();
    }
    None
}

/// The dispatcher for a table.
pub fn keymap(t: Table) -> Keybinds<Act> {
    let mut k = Keybinds::default();
    for (keys, act, _) in t {
        for s in *keys {
            k.bind(s, *act).expect("a valid key binding");
        }
    }
    k
}

/// Help rows: the keys as shown, and what they do.
pub fn help(t: Table) -> Vec<(String, &'static str)> {
    t.iter()
        .map(|(keys, _, what)| {
            let shown: Vec<String> = keys.iter().map(|k| shown(k)).collect();
            (shown.join(" "), *what)
        })
        .collect()
}

/// A binding as the help screen shows it: `Ctrl+d` as ctrl-d, `g g` as gg.
fn shown(k: &str) -> String {
    match k {
        "Down" => "↓".into(),
        "Up" => "↑".into(),
        "PageDown" => "PgDn".into(),
        "PageUp" => "PgUp".into(),
        "Shift+Tab" => "shift-Tab".into(),
        _ if k.starts_with("Ctrl+") => k.replacen("Ctrl+", "ctrl-", 1),
        _ => k.replace(' ', ""),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use keybinds::{Key, KeyInput, Mods};

    #[test]
    fn tables_parse_and_sequences_work() {
        for t in [PAGE, LIST] {
            keymap(t);
        }
        let mut k = keymap(PAGE);
        assert_eq!(k.dispatch(KeyInput::new('g', Mods::NONE)), None);
        assert_eq!(k.dispatch(KeyInput::new('g', Mods::NONE)), Some(&Act::Top));
        assert_eq!(
            k.dispatch(KeyInput::new(Key::Tab, Mods::SHIFT)),
            Some(&Act::List)
        );
        assert_eq!(
            k.dispatch(KeyInput::new('d', Mods::CTRL)),
            Some(&Act::HalfDown)
        );
        assert_eq!(help(PAGE)[6], ("gg Home".into(), "go to the start"));
        // A key that breaks off a sequence still counts.
        assert_eq!(dispatch(&mut k, KeyInput::new('g', Mods::NONE)), None);
        assert_eq!(
            dispatch(&mut k, KeyInput::new('j', Mods::NONE)),
            Some(Act::Down)
        );
    }

    #[test]
    fn every_action_has_one_row_per_mode() {
        for t in [PAGE, LIST] {
            let mut seen = std::collections::HashSet::new();
            assert!(t.iter().all(|(_, a, _)| seen.insert(*a)), "{t:?}");
        }
    }
}
