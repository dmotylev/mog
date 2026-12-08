//! What each key does, per mode. The tables also make the help screen, so
//! a binding and its description cannot drift apart.

use std::collections::{HashMap, HashSet};

use keybinds::{KeyInput, KeySeq, Keybinds};
use serde::Deserialize;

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
    Annotate,
    Notes,
    Send,
    Reviewed,
    NextChange,
    PrevChange,
    Changes,
    Flip,
    MarkRead,
    // The file list.
    ListNext,
    ListPrev,
    Pick,
    Leave,
    // Writing a comment.
    Save,
    Newline,
    Cancel,
    Left,
    Right,
    LineStart,
    LineEnd,
    DeleteBack,
    DeleteFwd,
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
    (
        &[")"],
        Act::NextChange,
        "next change since you last read the file",
    ),
    (&["("], Act::PrevChange, "previous change"),
    (&["D"], Act::Changes, "show or hide the changes"),
    (
        &["F"],
        Act::Flip,
        "flip changed pictures and diagrams: as they are, or as they were",
    ),
    (
        &["M"],
        Act::MarkRead,
        "mark the file as read, so its changes clear",
    ),
    (&["a"], Act::Annotate, "annotate the selected text"),
    (&["C"], Act::Notes, "show or hide annotations"),
    (
        &["S"],
        Act::Send,
        "paste all annotations into the agent's pane",
    ),
    (
        &["R"],
        Act::Reviewed,
        "done reviewing this file: paste its annotations, or say there are none",
    ),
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

/// Writing an annotation; other keys type.
pub const EDIT: Table = &[
    (&["Enter"], Act::Save, "save the annotation"),
    (
        &["Shift+Enter", "Alt+Enter", "Ctrl+j"],
        Act::Newline,
        "start a new line",
    ),
    (&["Esc"], Act::Cancel, "cancel"),
    (&["Left", "Ctrl+b"], Act::Left, "back a character"),
    (&["Right", "Ctrl+f"], Act::Right, "forward a character"),
    (&["Home", "Ctrl+a"], Act::LineStart, "start of the line"),
    (&["End", "Ctrl+e"], Act::LineEnd, "end of the line"),
    (&["Backspace", "Ctrl+h"], Act::DeleteBack, "delete back"),
    (&["Delete", "Ctrl+d"], Act::DeleteFwd, "delete forward"),
];

/// Mouse gestures, for the help screen.
pub const MOUSE: &[(&str, &str)] = &[
    ("drag", "select; letting go copies"),
    ("", "in a table: one cell's text, or whole cells as TSV"),
    ("2 clicks", "copy a table cell, or a header's column"),
    ("3 clicks", "copy a table row"),
    ("click an annotation", "edit it; saving it empty deletes it"),
];

/// Action names for the config file.
const NAMES: &[(&str, Act)] = &[
    ("down", Act::Down),
    ("up", Act::Up),
    ("half-down", Act::HalfDown),
    ("half-up", Act::HalfUp),
    ("page-down", Act::PageDown),
    ("page-up", Act::PageUp),
    ("top", Act::Top),
    ("bottom", Act::Bottom),
    ("search", Act::Find),
    ("next-match", Act::Next),
    ("prev-match", Act::Prev),
    ("clear", Act::Escape),
    ("source", Act::Source),
    ("centre", Act::Centre),
    ("reload", Act::Reload),
    ("redraw", Act::Redraw),
    ("list-files", Act::List),
    ("prev-file", Act::PrevFile),
    ("next-file", Act::NextFile),
    ("close-file", Act::Close),
    ("pop-out", Act::Pop),
    ("help", Act::Help),
    ("quit", Act::Quit),
    ("next-change", Act::NextChange),
    ("prev-change", Act::PrevChange),
    ("toggle-changes", Act::Changes),
    ("flip-pictures", Act::Flip),
    ("mark-read", Act::MarkRead),
    ("annotate", Act::Annotate),
    ("toggle-annotations", Act::Notes),
    ("send-annotations", Act::Send),
    // Their names before 0.7, still read.
    ("comment", Act::Annotate),
    ("toggle-comments", Act::Notes),
    ("send-comments", Act::Send),
    ("reviewed", Act::Reviewed),
    ("next", Act::ListNext),
    ("prev", Act::ListPrev),
    ("show", Act::Pick),
    ("back", Act::Leave),
    ("save", Act::Save),
    ("newline", Act::Newline),
    ("cancel", Act::Cancel),
    ("left", Act::Left),
    ("right", Act::Right),
    ("line-start", Act::LineStart),
    ("line-end", Act::LineEnd),
    ("delete-back", Act::DeleteBack),
    ("delete-forward", Act::DeleteFwd),
];

/// One key or several, as written in the config file.
#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
pub enum Binds {
    One(String),
    Many(Vec<String>),
}

/// `[keys.page]`, `[keys.list]` and `[keys.edit]`: action name to keys.
/// An action listed there loses its default keys.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeyConfig {
    #[serde(default)]
    pub page: HashMap<String, Binds>,
    #[serde(default)]
    pub list: HashMap<String, Binds>,
    #[serde(default)]
    pub edit: HashMap<String, Binds>,
}

/// A mode's bindings as in force: its rows, for help, and its dispatcher,
/// which remembers a key sequence in progress.
pub struct Mode {
    pub rows: Vec<(Vec<String>, Act, &'static str)>,
    pub map: Keybinds<Act>,
}

impl Mode {
    /// How the first key bound to `act` is shown, if any is.
    pub fn first(&self, act: Act) -> Option<String> {
        self.rows
            .iter()
            .find(|r| r.1 == act)
            .and_then(|r| r.0.first())
            .map(|k| shown(k))
    }
}

pub struct Keys {
    pub page: Mode,
    pub list: Mode,
    pub edit: Mode,
}

impl Default for Keys {
    fn default() -> Keys {
        Keys::new(&KeyConfig::default()).expect("the default keys are valid")
    }
}

impl Keys {
    pub fn new(c: &KeyConfig) -> Result<Keys, String> {
        Ok(Keys {
            page: mode(PAGE, &c.page, "page")?,
            list: mode(LIST, &c.list, "list")?,
            edit: mode(EDIT, &c.edit, "edit")?,
        })
    }
}

/// Table `t` with the config's keys in place of the defaults. Keys bound in
/// the config are taken from any default action that had them.
fn mode(t: Table, over: &HashMap<String, Binds>, name: &str) -> Result<Mode, String> {
    let mut mine: HashMap<Act, Vec<String>> = HashMap::new();
    for (action, binds) in over {
        let act = NAMES
            .iter()
            .find(|(n, _)| n == action)
            .map(|&(_, a)| a)
            .filter(|a| t.iter().any(|r| r.1 == *a))
            .ok_or_else(|| {
                let names: Vec<&str> = t
                    .iter()
                    .filter_map(|r| NAMES.iter().find(|(_, a)| *a == r.1).map(|(n, _)| *n))
                    .collect();
                format!(
                    "keys.{name}: no action {action:?}; there are {}",
                    names.join(", ")
                )
            })?;
        let keys = match binds {
            Binds::One(k) => vec![k.clone()],
            Binds::Many(ks) => ks.clone(),
        };
        mine.insert(act, keys);
    }
    let mut claimed = HashSet::new();
    for (act, keys) in &mine {
        for k in keys {
            let seq: KeySeq = k.parse().map_err(|e| {
                let action = NAMES.iter().find(|(_, a)| a == act).map_or("", |(n, _)| n);
                format!("keys.{name}.{action}: {k:?}: {e}")
            })?;
            claimed.insert(seq);
        }
    }
    let rows: Vec<(Vec<String>, Act, &'static str)> = t
        .iter()
        .map(|(keys, act, what)| {
            let keys = match mine.get(act) {
                Some(ks) => ks.clone(),
                None => keys
                    .iter()
                    .filter(|k| k.parse::<KeySeq>().map_or(true, |s| !claimed.contains(&s)))
                    .map(|k| k.to_string())
                    .collect(),
            };
            (keys, *act, *what)
        })
        .collect();
    let mut map = Keybinds::default();
    for (keys, act, _) in &rows {
        for k in keys {
            map.bind(k, *act)
                .map_err(|e| format!("keys.{name}: {k:?}: {e}"))?;
        }
    }
    Ok(Mode { rows, map })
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

/// A `[keys.MODE]` section with every action commented out at its
/// default keys, for `--print-config`.
pub fn config_section(mode: &str, t: Table) -> String {
    let rows: Vec<(String, &str)> = t
        .iter()
        .map(|(keys, act, what)| {
            let name = NAMES.iter().find(|(_, a)| a == act).map_or("", |(n, _)| n);
            let quoted: Vec<String> = keys.iter().map(|k| format!("{k:?}")).collect();
            let value = match quoted.as_slice() {
                [one] => one.clone(),
                many => format!("[{}]", many.join(", ")),
            };
            (format!("# {name} = {value}"), *what)
        })
        .collect();
    let w = rows
        .iter()
        .map(|(l, _)| l.chars().count())
        .max()
        .unwrap_or(0);
    let mut out = format!("[keys.{mode}]\n");
    for (line, what) in rows {
        out.push_str(&format!("{line:w$}  # {what}\n"));
    }
    out
}

/// Help rows: the keys as shown, and what they do. Unbound actions are
/// left out.
pub fn help(m: &Mode) -> Vec<(String, &'static str)> {
    help_rows(m).into_iter().map(|(k, _, w)| (k, w)).collect()
}

/// The help screen's rows of `m`, with their actions.
pub fn help_rows(m: &Mode) -> Vec<(String, Act, &'static str)> {
    m.rows
        .iter()
        .filter(|(keys, _, _)| !keys.is_empty())
        .map(|(keys, act, what)| {
            let shown: Vec<String> = keys.iter().map(|k| shown(k)).collect();
            (shown.join(" "), *act, *what)
        })
        .collect()
}

/// The part of the help screen a page key is in, in the order they come.
pub const SECTIONS: &[&str] = &[
    "Moving",
    "Searching",
    "Viewing",
    "Files",
    "Changes since you last read",
    "Annotations",
    "General",
];

/// Which of `SECTIONS` a page action is in.
pub fn section(act: Act) -> usize {
    use Act::*;
    match act {
        Down | Up | HalfDown | HalfUp | PageDown | PageUp | Top | Bottom => 0,
        Find | Next | Prev | Escape => 1,
        Source | Centre => 2,
        List | PrevFile | NextFile | Close | Pop => 3,
        NextChange | PrevChange | Changes | Flip | MarkRead => 4,
        Annotate | Notes | Send | Reviewed => 5,
        _ => 6,
    }
}

/// A binding as the help screen shows it: `Ctrl+d` as ctrl-d, `g g` as
/// gg, and on macOS `Super` as cmd and `Alt` as opt.
fn shown(k: &str) -> String {
    let mac = cfg!(target_os = "macos");
    k.split(' ')
        .map(|combo| {
            let mut parts: Vec<&str> = combo.split('+').collect();
            let key = match parts.pop().unwrap_or("") {
                "Down" => "↓",
                "Up" => "↑",
                "PageDown" => "PgDn",
                "PageUp" => "PgUp",
                k => k,
            };
            let mut s: String = parts
                .iter()
                .map(|m| match *m {
                    "Ctrl" | "Control" => "ctrl-",
                    "Alt" | "Option" if mac => "opt-",
                    "Alt" | "Option" => "alt-",
                    "Super" | "Cmd" | "Command" | "Mod" if mac => "cmd-",
                    "Super" | "Cmd" | "Command" | "Mod" => "super-",
                    "Shift" => "shift-",
                    _ => "",
                })
                .collect();
            s.push_str(key);
            s
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use keybinds::KeyInput;

    fn press(s: &str) -> KeyInput {
        s.parse().unwrap()
    }

    fn config(toml: &str) -> Result<Keys, String> {
        let c: KeyConfig = toml::from_str(toml).map_err(|e| e.to_string())?;
        Keys::new(&c)
    }

    #[test]
    fn defaults_and_sequences() {
        let mut k = Keys::default();
        let m = &mut k.page.map;
        assert_eq!(dispatch(m, press("g")), None);
        assert_eq!(dispatch(m, press("g")), Some(Act::Top));
        assert_eq!(dispatch(m, press("Shift+Tab")), Some(Act::List));
        assert_eq!(dispatch(m, press("Ctrl+d")), Some(Act::HalfDown));
        // A key that breaks off a sequence still counts.
        assert_eq!(dispatch(m, press("g")), None);
        assert_eq!(dispatch(m, press("j")), Some(Act::Down));
        assert_eq!(help(&k.page)[6], ("gg Home".into(), "go to the start"));
        assert_eq!(k.page.first(Act::Annotate).as_deref(), Some("a"));
        assert_eq!(
            shown("Ctrl+Alt+Super+J"),
            if cfg!(target_os = "macos") {
                "ctrl-opt-cmd-J"
            } else {
                "ctrl-alt-super-J"
            }
        );
        assert_eq!(shown("Shift+Tab"), "shift-Tab");
    }

    #[test]
    fn the_config_rebinds() {
        let mut k = config(
            "[page]\nsend-comments = [\"S\", \"Super+S\"]\ncomment = \"x\"\nquit = []\n\
             [edit]\nnewline = \"Alt+Enter\"\n",
        )
        .unwrap();
        let m = &mut k.page.map;
        assert_eq!(dispatch(m, press("Super+S")), Some(Act::Send));
        assert_eq!(
            dispatch(m, press("x")),
            Some(Act::Annotate),
            "taken from close-file"
        );
        assert_eq!(dispatch(m, press("a")), None, "a default no more");
        assert_eq!(dispatch(m, press("q")), None, "unbound");
        assert!(help(&k.page).iter().all(|(_, w)| *w != "quit"));
        assert!(
            k.page
                .rows
                .iter()
                .any(|r| r.1 == Act::Close && r.0.is_empty())
        );
        assert_eq!(dispatch(&mut k.edit.map, press("Shift+Enter")), None);
        assert_eq!(
            dispatch(&mut k.edit.map, press("Alt+Enter")),
            Some(Act::Newline)
        );
    }

    #[test]
    fn config_mistakes_say_where() {
        let e = config("[page]\nsend = \"S\"\n").err().unwrap();
        assert!(
            e.contains("keys.page: no action \"send\"") && e.contains("send-annotations"),
            "{e}"
        );
        let e = config("[page]\nquit = \"Ctrl+\"\n").err().unwrap();
        assert!(e.starts_with("keys.page.quit: \"Ctrl+\""), "{e}");
        let e = config("[list]\nsave = \"s\"\n").err().unwrap();
        assert!(e.contains("keys.list: no action \"save\""), "{e}");
        assert!(config("[pages]\n").is_err());
    }

    #[test]
    fn every_action_has_one_row_per_mode_and_a_name() {
        for t in [PAGE, LIST, EDIT] {
            let mut seen = HashSet::new();
            assert!(t.iter().all(|(_, a, _)| seen.insert(*a)), "{t:?}");
            for (_, a, _) in t {
                assert!(NAMES.iter().any(|(_, n)| n == a), "{a:?} has no name");
            }
        }
    }
}
