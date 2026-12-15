//! What each key does, per mode. The tables also make the help screen, so
//! a binding and its description cannot drift apart.

use std::collections::{HashMap, HashSet};

use keybinds::{KeyInput, KeySeq, Keybinds};
use serde::Deserialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Act {
    Down,
    Up,
    ScrollDown,
    ScrollUp,
    WordFwd,
    WordBack,
    WordEnd,
    BigWordFwd,
    BigWordBack,
    BigWordEnd,
    FirstChar,
    ParaFwd,
    ParaBack,
    FindFwd,
    FindBack,
    TillFwd,
    TillBack,
    FindAgain,
    FindAgainBack,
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
    Visual,
    VisualLine,
    Yank,
    SelectMatch,
    Source,
    View,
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
    SendQuit,
    QuitNow,
    Annotate,
    Notes,
    Send,
    Reviewed,
    CopyNotes,
    DeleteNotes,
    DeleteAllNotes,
    UndoDelete,
    RedoDelete,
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
    // On an annotation's band, in normal mode.
    DeleteChar,
    Replace,
    DeleteCharBack,
    DeleteToEnd,
    ChangeToEnd,
    Put,
    PutBefore,
    Undo,
    Redo,
    InsertHere,
    AppendHere,
    InsertStart,
    AppendEnd,
    OpenBelow,
    OpenAbove,
    Delete,
    Change,
    Save,
    Newline,
    Left,
    Right,
    LineStart,
    LineEnd,
    DeleteBack,
    DeleteFwd,
    DeleteWordBack,
    DeleteLineStart,
    DeleteLineEnd,
}

/// Keys, in the binding syntax of the keybinds crate, what they do, and
/// how the help screen describes it.
pub type Table = &'static [(&'static [&'static str], Act, &'static str)];

pub const PAGE: Table = &[
    (&["j", "Down", "Enter", "Ctrl+n"], Act::Down, "down a line"),
    (&["k", "Up", "Ctrl+p"], Act::Up, "up a line"),
    (&["h", "Left"], Act::Left, "left a character"),
    (&["l", "Right"], Act::Right, "right a character"),
    (&["w"], Act::WordFwd, "next word"),
    (&["b"], Act::WordBack, "back a word"),
    (&["e"], Act::WordEnd, "end of the word"),
    (
        &["W"],
        Act::BigWordFwd,
        "next WORD: anything between blanks",
    ),
    (&["B"], Act::BigWordBack, "back a WORD"),
    (&["E"], Act::BigWordEnd, "end of the WORD"),
    (&["0"], Act::LineStart, "start of the line"),
    (&["^"], Act::FirstChar, "first character of the line"),
    (&["$"], Act::LineEnd, "end of the line"),
    (&["}"], Act::ParaFwd, "next blank line"),
    (&["{"], Act::ParaBack, "previous blank line"),
    (&["f"], Act::FindFwd, "on to the next CHAR typed after it"),
    (&["F"], Act::FindBack, "back to CHAR"),
    (&["t"], Act::TillFwd, "up to the next CHAR"),
    (&["T"], Act::TillBack, "back up to CHAR"),
    (&[";"], Act::FindAgain, "repeat f, F, t or T"),
    (&[","], Act::FindAgainBack, "repeat it the other way"),
    (&["Ctrl+e"], Act::ScrollDown, "scroll the view down a line"),
    (&["Ctrl+y"], Act::ScrollUp, "scroll the view up a line"),
    (&["Ctrl+d"], Act::HalfDown, "down half a page"),
    (&["Ctrl+u"], Act::HalfUp, "up half a page"),
    (
        &["Space", "Ctrl+f", "PageDown"],
        Act::PageDown,
        "down a page",
    ),
    (&["Ctrl+b", "PageUp"], Act::PageUp, "up a page"),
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
    (&["v"], Act::Visual, "select from the cursor, as it moves"),
    (
        &["V"],
        Act::VisualLine,
        "select whole lines from the cursor's",
    ),
    (
        &["y"],
        Act::Yank,
        "copy the selection, or with a motion: yw, y$, yy",
    ),
    (&["g n"], Act::SelectMatch, "select the next search match"),
    (
        &["s"],
        Act::Source,
        "switch between the page and its Markdown source",
    ),
    (
        &["Alt+z"],
        Act::View,
        "show the diagram or picture nearest the cursor on its own, at full size",
    ),
    (
        &["Alt+c"],
        Act::Centre,
        "centre pictures and tables, or align them left",
    ),
    // Reloading is automatic; Ctrl+l does it too. Bindable in the config.
    (&[], Act::Reload, "reload the file"),
    (
        &["Ctrl+l"],
        Act::Redraw,
        "redraw the screen and reload the file",
    ),
    (
        &["Tab", "Shift+Tab"],
        Act::List,
        "list open files, starting at the one shown before",
    ),
    (&["["], Act::PrevFile, "previous file"),
    (&["]"], Act::NextFile, "next file"),
    (
        &["Ctrl+w"],
        Act::Close,
        "close the file; closing the last one quits",
    ),
    (&["Ctrl+o"], Act::Pop, "move the file to a pane of its own"),
    (
        &[")"],
        Act::NextChange,
        "next change since you last read the file",
    ),
    (&["("], Act::PrevChange, "previous change"),
    (&["Alt+d"], Act::Changes, "show or hide the changes"),
    (
        &["Alt+p"],
        Act::Flip,
        "flip changed pictures and diagrams: as they are, or as they were",
    ),
    (
        &["Alt+s"],
        Act::MarkRead,
        "mark the file as read, so its changes clear",
    ),
    (
        &["a"],
        Act::Annotate,
        "annotate the selection or the word under the cursor; on an annotation, edit it",
    ),
    (&["Ctrl+a"], Act::Notes, "show or hide annotations"),
    (
        &["Ctrl+s"],
        Act::Reviewed,
        "done reviewing this file: paste its annotations, or say there are none",
    ),
    (
        &["Ctrl+S"],
        Act::Send,
        "paste all annotations, of every file, into the agent's pane",
    ),
    (
        &["Y"],
        Act::CopyNotes,
        "copy all annotations, of every file, to the clipboard, as they would be pasted",
    ),
    (&["D"], Act::DeleteNotes, "delete this file's annotations"),
    (
        &["Ctrl+D"],
        Act::DeleteAllNotes,
        "delete all annotations, of every file",
    ),
    (
        &["u"],
        Act::UndoDelete,
        "bring back the annotations deleted last",
    ),
    (&["Ctrl+r"], Act::RedoDelete, "delete them again"),
    (&["?", "F1", "Alt+/"], Act::Help, "show this help"),
    (
        &["q"],
        Act::Quit,
        "quit; with annotations not sent yet, asks first, and q again quits",
    ),
    (
        &["Z Z"],
        Act::SendQuit,
        "send the annotations, then quit, as vim's write and quit",
    ),
    (
        &["Z Q", "Ctrl+c"],
        Act::QuitNow,
        "quit at once, dropping annotations not sent, as vim's quit without writing",
    ),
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
    (&["?", "F1", "Alt+/"], Act::Help, "show the keys"),
];

/// Writing an annotation; other keys type.
/// On an annotation's band, in normal mode: vim's editing commands. Other
/// keys are the page's.
pub const BAND: Table = &[
    (&["x"], Act::DeleteChar, "delete the character"),
    (&["X"], Act::DeleteCharBack, "delete the character before"),
    (
        &["r"],
        Act::Replace,
        "replace the character with the next one typed: rx",
    ),
    (
        &["d"],
        Act::Delete,
        "delete, with a motion: dw, d$, dd, diw",
    ),
    (
        &["c"],
        Act::Change,
        "change, with a motion: cw, c$, cc, ciw",
    ),
    (&["D"], Act::DeleteToEnd, "delete to the end of the line"),
    (&["C"], Act::ChangeToEnd, "change to the end of the line"),
    (&["p"], Act::Put, "put what was deleted or copied, after"),
    (&["P"], Act::PutBefore, "put it before"),
    (&["u"], Act::Undo, "undo"),
    (&["Ctrl+r"], Act::Redo, "redo"),
    (&["i"], Act::InsertHere, "write before the cursor"),
    (&["a"], Act::AppendHere, "write after the cursor"),
    (&["I"], Act::InsertStart, "write at the start of the line"),
    (&["A"], Act::AppendEnd, "write at the end of the line"),
    (&["o"], Act::OpenBelow, "write on a new line below"),
    (&["O"], Act::OpenAbove, "write on a new line above"),
];

pub const EDIT: Table = &[
    (&["Alt+/", "F1"], Act::Help, "show the keys"),
    // As in a chat: Enter is done, Shift+Enter a new line. Alt+Enter and
    // Ctrl+j start one in any terminal, where Shift+Enter arrives as Enter.
    (
        &["Enter", "Esc"],
        Act::Save,
        "done: keep the annotation, or drop it if empty",
    ),
    (
        &["Shift+Enter", "Alt+Enter", "Ctrl+j"],
        Act::Newline,
        "start a new line",
    ),
    (&["Left", "Ctrl+b"], Act::Left, "back a character"),
    (&["Right", "Ctrl+f"], Act::Right, "forward a character"),
    (&["Home", "Ctrl+a"], Act::LineStart, "start of the line"),
    (&["End", "Ctrl+e"], Act::LineEnd, "end of the line"),
    (&["Alt+Left"], Act::WordBack, "back a word"),
    (&["Alt+Right"], Act::WordFwd, "forward a word"),
    (&["Up"], Act::Up, "up a line"),
    (&["Down"], Act::Down, "down a line"),
    (&["Backspace", "Ctrl+h"], Act::DeleteBack, "delete back"),
    (&["Delete", "Ctrl+d"], Act::DeleteFwd, "delete forward"),
    (
        &["Ctrl+w", "Alt+Backspace"],
        Act::DeleteWordBack,
        "delete the word before",
    ),
    (
        &["Ctrl+u"],
        Act::DeleteLineStart,
        "delete to the start of the line",
    ),
    (
        &["Ctrl+k"],
        Act::DeleteLineEnd,
        "delete to the end of the line",
    ),
];

/// Mouse gestures, for the help screen.
pub const MOUSE: &[(&str, &str)] = &[
    ("drag", "select; letting go copies"),
    ("", "in a table: one cell's text, or whole cells as TSV"),
    ("2 clicks", "copy a table cell, or a header's column"),
    ("3 clicks", "copy a table row"),
    ("click an annotation", "edit it; saving it empty deletes it"),
    (
        "click a diagram",
        "show it, or a picture, on its own at full size",
    ),
];

/// The picture viewer's keys, for the help screen.
pub const VIEWER: &[(&str, &str)] = &[
    ("+ - =", "zoom in, out, or back to the starting size"),
    ("hjkl, arrows, wheel, drag", "move around the picture"),
    ("Ctrl+d Ctrl+u, Space", "move by half a screen, or a screen"),
    ("g G 0 $", "go to the top, bottom, left or right edge"),
    ("y", "copy a diagram's source, or a picture's alt text"),
    ("click, Alt+z, Esc, q", "go back to the page"),
];

/// Action names for the config file.
const NAMES: &[(&str, Act)] = &[
    ("down", Act::Down),
    ("up", Act::Up),
    ("scroll-down", Act::ScrollDown),
    ("scroll-up", Act::ScrollUp),
    ("word", Act::WordFwd),
    ("word-back", Act::WordBack),
    ("word-end", Act::WordEnd),
    ("big-word", Act::BigWordFwd),
    ("big-word-back", Act::BigWordBack),
    ("big-word-end", Act::BigWordEnd),
    ("first-char", Act::FirstChar),
    ("paragraph", Act::ParaFwd),
    ("paragraph-back", Act::ParaBack),
    ("find", Act::FindFwd),
    ("find-back", Act::FindBack),
    ("till", Act::TillFwd),
    ("till-back", Act::TillBack),
    ("find-again", Act::FindAgain),
    ("find-again-back", Act::FindAgainBack),
    ("visual", Act::Visual),
    ("visual-line", Act::VisualLine),
    ("yank", Act::Yank),
    ("select-match", Act::SelectMatch),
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
    ("view", Act::View),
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
    ("send-and-quit", Act::SendQuit),
    ("quit-now", Act::QuitNow),
    ("next-change", Act::NextChange),
    ("prev-change", Act::PrevChange),
    ("toggle-changes", Act::Changes),
    ("flip-pictures", Act::Flip),
    ("mark-read", Act::MarkRead),
    ("annotate", Act::Annotate),
    ("toggle-annotations", Act::Notes),
    ("send-annotations", Act::Send),
    ("copy-annotations", Act::CopyNotes),
    ("delete-annotations", Act::DeleteNotes),
    ("delete-all-annotations", Act::DeleteAllNotes),
    ("undo-delete", Act::UndoDelete),
    ("redo-delete", Act::RedoDelete),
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
    ("left", Act::Left),
    ("right", Act::Right),
    ("line-start", Act::LineStart),
    ("line-end", Act::LineEnd),
    ("delete-back", Act::DeleteBack),
    ("delete-forward", Act::DeleteFwd),
    ("delete-char", Act::DeleteChar),
    ("replace", Act::Replace),
    ("delete-char-back", Act::DeleteCharBack),
    ("delete-to-end", Act::DeleteToEnd),
    ("change-to-end", Act::ChangeToEnd),
    ("put", Act::Put),
    ("put-before", Act::PutBefore),
    ("undo", Act::Undo),
    ("redo", Act::Redo),
    ("insert", Act::InsertHere),
    ("append", Act::AppendHere),
    ("insert-start", Act::InsertStart),
    ("append-end", Act::AppendEnd),
    ("open-below", Act::OpenBelow),
    ("open-above", Act::OpenAbove),
    ("delete", Act::Delete),
    ("change", Act::Change),
    ("delete-word-back", Act::DeleteWordBack),
    ("delete-line-start", Act::DeleteLineStart),
    ("delete-line-end", Act::DeleteLineEnd),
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
    pub band: HashMap<String, Binds>,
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
    /// Whether `k` alone is bound to `act`.
    pub fn binds(&self, act: Act, k: KeyInput) -> bool {
        self.rows.iter().any(|r| {
            r.1 == act
                && r.0
                    .iter()
                    .any(|s| s.parse::<KeyInput>().is_ok_and(|b| b == k))
        })
    }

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
    pub band: Mode,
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
            band: mode(BAND, &c.band, "band")?,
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
    "Searching and selecting",
    "Viewing",
    "Files",
    "Changes since you last read",
    "Annotations",
    "General",
];

/// Whether `act` moves the cursor, so an operator can act up to where it
/// goes. f, F, t and T are, once their character comes.
pub fn is_motion(act: Act) -> bool {
    use Act::*;
    matches!(
        act,
        Down | Up
            | Left
            | Right
            | WordFwd
            | WordBack
            | WordEnd
            | BigWordFwd
            | BigWordBack
            | BigWordEnd
            | LineStart
            | FirstChar
            | LineEnd
            | ParaFwd
            | ParaBack
            | Top
            | Bottom
            | FindAgain
            | FindAgainBack
    )
}

/// Which of `SECTIONS` a page action is in.
pub fn section(act: Act) -> usize {
    use Act::*;
    match act {
        Down | Up | Left | Right | WordFwd | WordBack | WordEnd | BigWordFwd | BigWordBack
        | BigWordEnd | LineStart | FirstChar | LineEnd | ParaFwd | ParaBack | FindFwd
        | FindBack | TillFwd | TillBack | FindAgain | FindAgainBack | ScrollDown | ScrollUp
        | HalfDown | HalfUp | PageDown | PageUp | Top | Bottom => 0,
        Find | Next | Prev | Escape | Visual | VisualLine | Yank | SelectMatch => 1,
        Source | View | Centre => 2,
        List | PrevFile | NextFile | Close | Pop => 3,
        NextChange | PrevChange | Changes | Flip | MarkRead => 4,
        Annotate | Notes | Send | Reviewed | CopyNotes | DeleteNotes | DeleteAllNotes
        | UndoDelete | RedoDelete => 5,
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
            // A capital letter with other modifiers is typed with Shift.
            match key.chars().collect::<Vec<_>>()[..] {
                [c] if c.is_ascii_uppercase() && !parts.is_empty() => {
                    s.push_str("shift-");
                    s.push(c.to_ascii_lowercase());
                }
                _ => s.push_str(key),
            }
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
        assert_eq!(dispatch(m, press("$")), Some(Act::LineEnd));
        assert_eq!(dispatch(m, press("0")), Some(Act::LineStart));
        assert_eq!(dispatch(m, press("{")), Some(Act::ParaBack));
        assert_eq!(dispatch(m, press(";")), Some(Act::FindAgain));
        assert_eq!(dispatch(m, press(",")), Some(Act::FindAgainBack));
        assert_eq!(dispatch(m, press("^")), Some(Act::FirstChar));
        assert_eq!(dispatch(m, press("Ctrl+s")), Some(Act::Reviewed));
        assert_eq!(dispatch(m, press("Ctrl+S")), Some(Act::Send));
        assert_eq!(dispatch(m, press("Y")), Some(Act::CopyNotes));
        assert_eq!(dispatch(m, press("D")), Some(Act::DeleteNotes));
        assert_eq!(dispatch(m, press("Ctrl+D")), Some(Act::DeleteAllNotes));
        assert_eq!(dispatch(m, press("u")), Some(Act::UndoDelete));
        assert_eq!(dispatch(m, press("Ctrl+r")), Some(Act::RedoDelete));
        assert_eq!(dispatch(m, press("Alt+s")), Some(Act::MarkRead));
        assert!(help(&k.page).contains(&("gg Home".into(), "go to the start")));
        assert_eq!(k.page.first(Act::Annotate).as_deref(), Some("a"));
        assert_eq!(
            shown("Ctrl+Alt+Super+J"),
            if cfg!(target_os = "macos") {
                "ctrl-opt-cmd-shift-j"
            } else {
                "ctrl-alt-super-shift-j"
            }
        );
        assert_eq!(shown("Shift+Tab"), "shift-Tab");
        assert_eq!(shown("Ctrl+S"), "ctrl-shift-s");
        assert_eq!(shown("G"), "G");
    }

    #[test]
    fn the_config_rebinds() {
        let mut k = config(
            "[page]\nsend-comments = [\"S\", \"Super+S\"]\ncomment = \"Ctrl+w\"\nquit = []\n\
             [edit]\nnewline = \"Alt+Enter\"\n",
        )
        .unwrap();
        let m = &mut k.page.map;
        assert_eq!(dispatch(m, press("Super+S")), Some(Act::Send));
        assert_eq!(
            dispatch(m, press("Ctrl+w")),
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
