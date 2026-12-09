//! The controlling terminal: raw mode, size, and decoding its input.

use keybinds::{Key, KeyInput, Mods};
use std::os::fd::OwnedFd;

use rustix::fs::{Mode, OFlags, open};
use rustix::io::Errno;
use rustix::termios::{
    OptionalActions, SpecialCodeIndex, Termios, Winsize, tcgetattr, tcgetwinsize, tcsetattr,
};

use crate::raster::Rgb;

/// `/dev/tty` in raw mode, restored when dropped.
pub struct Tty {
    fd: OwnedFd,
    old: Termios,
}

impl Tty {
    pub fn open() -> Result<Tty, String> {
        let fd = open(
            "/dev/tty",
            OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOCTTY,
            Mode::empty(),
        )
        .map_err(|e| format!("no terminal: {e}"))?;
        let old = tcgetattr(&fd).map_err(|e| e.to_string())?;
        let mut raw = old.clone();
        raw.make_raw();
        // Reads return empty after 100 ms, which also tells a bare Escape
        // from the start of a sequence.
        raw.special_codes[SpecialCodeIndex::VMIN] = 0;
        raw.special_codes[SpecialCodeIndex::VTIME] = 1;
        tcsetattr(&fd, OptionalActions::Now, &raw).map_err(|e| e.to_string())?;
        Ok(Tty { fd, old })
    }

    pub fn read(&self, b: &mut [u8]) -> Result<usize, Errno> {
        loop {
            match rustix::io::read(&self.fd, &mut *b) {
                Err(Errno::INTR) => continue,
                r => return r,
            }
        }
    }

    pub fn write(&self, mut b: &[u8]) -> Result<(), Errno> {
        while !b.is_empty() {
            match rustix::io::write(&self.fd, b) {
                Ok(n) => b = &b[n..],
                Err(Errno::INTR | Errno::AGAIN) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    pub fn size(&self) -> Option<Winsize> {
        tcgetwinsize(&self.fd).ok()
    }
}

impl Drop for Tty {
    fn drop(&mut self) {
        let _ = tcsetattr(&self.fd, OptionalActions::Now, &self.old);
    }
}

/// A key press, a mouse report or a terminal reply.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Key(KeyInput),
    /// The body of a CSI, OSC or APC reply, with its introducer.
    Reply(String),
    Mouse(Mouse),
}

/// An SGR mouse report (mode 1006), with 0-based cell coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mouse {
    /// The button code: 0 to 2 for buttons, with 32 added for motion and
    /// 64 and 65 for the wheel; modifier bits are removed.
    pub button: u16,
    pub col: usize,
    pub row: usize,
    pub release: bool,
}

/// Parses the body of `CSI < b ; x ; y M` or `m`.
fn parse_mouse(s: &str) -> Option<Mouse> {
    let release = s.ends_with('m');
    let body = s.strip_prefix("[<")?.strip_suffix(['M', 'm'])?;
    let mut it = body.split(';').map(|v| v.parse::<usize>().ok());
    let (b, x, y) = (it.next()??, it.next()??, it.next()??);
    Some(Mouse {
        button: (b & !0b1_1100) as u16, // drop shift, alt and ctrl
        col: x.saturating_sub(1),
        row: y.saturating_sub(1),
        release,
    })
}

/// `c` typed with Shift on a US keyboard.
fn shifted(c: char) -> char {
    const PAIRS: &str = "1!2@3#4$5%6^7&8*9(0)-_=+[{]}\\|;:'\",<.>/?`~";
    if c.is_ascii_lowercase() {
        return c.to_ascii_uppercase();
    }
    let p: Vec<char> = PAIRS.chars().collect();
    p.chunks(2)
        .find(|pair| pair[0] == c)
        .map_or(c, |pair| pair[1])
}

fn key(k: impl Into<Key>, mods: Mods) -> Option<Event> {
    Some(Event::Key(KeyInput::new(k, mods)))
}

/// Modifiers from the 1-based parameter of a CSI key: 1 plus bits for
/// Shift, Alt, Ctrl and Super.
fn mods(p: Option<u32>) -> Mods {
    let bits = p.unwrap_or(1).saturating_sub(1);
    let mut m = Mods::NONE;
    for (bit, md) in [
        (1, Mods::SHIFT),
        (2, Mods::ALT),
        (4, Mods::CTRL),
        (8, Mods::SUPER),
    ] {
        if bits & bit != 0 {
            m |= md;
        }
    }
    m
}

/// A key from the body of a CSI or SS3 sequence, such as `[A`, `[1;5A`,
/// `[5~` or, from the Kitty keyboard protocol, `[13;2u`.
fn csi_key(s: &str) -> Option<Event> {
    let (intro, rest) = s.split_at(1);
    let (params, end) = rest.split_at(rest.len().checked_sub(1)?);
    if params.starts_with(['?', '>', '<', '=']) {
        return None; // a reply
    }
    let mut ps = params.split(';');
    let (first, alt) = {
        let mut f = ps
            .next()
            .unwrap_or("")
            .split(':')
            .map(|n| n.parse::<u32>().ok());
        (f.next().flatten(), f.next().flatten())
    };
    let m = mods(ps.next().and_then(|p| p.split(':').next()?.parse().ok()));
    let named = |k: Key| key(k, m);
    match (intro, end) {
        (_, "A") => named(Key::Up),
        (_, "B") => named(Key::Down),
        (_, "C") => named(Key::Right),
        (_, "D") => named(Key::Left),
        (_, "H") => named(Key::Home),
        (_, "F") => named(Key::End),
        ("[", "Z") => key(Key::Tab, Mods::SHIFT),
        // F1: SS3 P, or CSI P with modifiers. Only F1, for help: F3's
        // CSI R would read as a cursor position reply.
        (_, "P") => named(Key::F1),
        ("[", "~") => named(match first? {
            1 | 7 => Key::Home,
            2 => Key::Insert,
            3 => Key::Delete,
            4 | 8 => Key::End,
            5 => Key::PageUp,
            6 => Key::PageDown,
            11 => Key::F1,
            _ => return None,
        }),
        ("[", "u") => named(match first? {
            13 => Key::Enter,
            9 => Key::Tab,
            27 => Key::Esc,
            127 => Key::Backspace,
            // With Shift, the shifted character: from the terminal if it
            // says, as with Kitty flag 4, or else as on a US keyboard.
            c if m.contains(Mods::SHIFT) => Key::Char(match alt {
                Some(a) => char::from_u32(a)?,
                None => shifted(char::from_u32(c)?),
            }),
            c => Key::Char(char::from_u32(c)?),
        }),
        _ => None,
    }
}

/// Splits terminal input into events, keeping incomplete sequences.
#[derive(Default)]
pub struct Decoder {
    buf: Vec<u8>,
}

impl Decoder {
    /// Consumes input. Empty input means a read timed out, so a pending
    /// partial sequence is taken to be an Escape press.
    pub fn feed(&mut self, input: &[u8]) -> Vec<Event> {
        self.buf.extend_from_slice(input);
        let mut out = Vec::new();
        while !self.buf.is_empty() {
            let (mut ev, mut n) = decode(&self.buf);
            if n == 0 {
                let string =
                    self.buf.len() > 1 && b"]_PX^".contains(&self.buf[1]) && self.buf.len() < 4096;
                if !input.is_empty() || string {
                    break;
                }
                n = self.buf.len();
                ev = if n == 1 {
                    key(Key::Esc, Mods::NONE)
                } else {
                    None
                };
            }
            self.buf.drain(..n);
            out.extend(ev);
        }
        out
    }
}

/// The first event and its length, or length 0 if `b` is incomplete.
fn decode(b: &[u8]) -> (Option<Event>, usize) {
    if b[0] != 0x1b {
        return match b[0] {
            b'\r' | b'\n' => (key(Key::Enter, Mods::NONE), 1),
            b'\t' => (key(Key::Tab, Mods::NONE), 1),
            0x7f | 8 => (key(Key::Backspace, Mods::NONE), 1),
            c @ 1..=26 => (key((b'a' + c - 1) as char, Mods::CTRL), 1),
            0..0x20 => (None, 1),
            _ => {
                let n = utf8_len(b[0]);
                if b.len() < n {
                    return (None, 0);
                }
                match std::str::from_utf8(&b[..n])
                    .ok()
                    .and_then(|s| s.chars().next())
                {
                    Some(c) => (key(c, Mods::NONE), n),
                    None => (None, 1),
                }
            }
        };
    }
    if b.len() < 2 {
        return (None, 0);
    }
    match b[1] {
        0x1b => (key(Key::Esc, Mods::NONE), 1),
        b'[' => {
            for i in 2..b.len() {
                if (0x40..=0x7e).contains(&b[i]) {
                    let s = String::from_utf8_lossy(&b[1..=i]).into_owned();
                    if let Some(m) = parse_mouse(&s) {
                        return (Some(Event::Mouse(m)), i + 1);
                    }
                    return match csi_key(&s) {
                        Some(k) => (Some(k), i + 1),
                        None => (Some(Event::Reply(s)), i + 1),
                    };
                }
            }
            (None, 0)
        }
        b'O' => {
            if b.len() < 3 {
                return (None, 0);
            }
            (csi_key(&String::from_utf8_lossy(&b[1..3])), 3)
        }
        b']' | b'_' | b'P' | b'X' | b'^' => {
            for i in 2..b.len() {
                let end = match b[i] {
                    7 => 1,
                    0x1b if b.get(i + 1) == Some(&b'\\') => 2,
                    _ => continue,
                };
                return (
                    Some(Event::Reply(String::from_utf8_lossy(&b[1..i]).into_owned())),
                    i + end,
                );
            }
            (None, 0)
        }
        c @ 0x20..0x7f => (key(c as char, Mods::ALT), 2),
        _ => (None, 2),
    }
}

fn utf8_len(b: u8) -> usize {
    match b {
        0xf0.. => 4,
        0xe0.. => 3,
        0xc0.. => 2,
        _ => 1,
    }
}

/// Parses an OSC 10 or 11 colour reply into (10 or 11, colour).
pub fn parse_color(r: &str) -> Option<(u8, Rgb)> {
    let (which, rest) = r.strip_prefix(']')?.split_once(';')?;
    let which = match which {
        "10" => 10,
        "11" => 11,
        _ => return None,
    };
    let body = rest
        .strip_prefix("rgb:")
        .or_else(|| rest.strip_prefix("rgba:"))?;
    let mut parts = body.split('/');
    let mut c = [0u8; 3];
    for v in &mut c {
        let h = parts.next()?;
        if h.is_empty() || h.len() > 4 {
            return None;
        }
        let n = u32::from_str_radix(h, 16).ok()?;
        *v = (n * 255 / ((1 << (4 * h.len())) - 1)) as u8;
    }
    Some((which, c))
}

/// Parses a CSI 16 t reply into cell (width, height) in pixels.
pub fn parse_cell_size(r: &str) -> Option<(usize, usize)> {
    let (h, w) = r.strip_prefix("[6;")?.strip_suffix('t')?.split_once(';')?;
    Some((w.parse().ok()?, h.parse().ok()?))
}

/// Whether `r` answers the primary device attributes query.
pub fn is_da1(r: &str) -> bool {
    r.strip_prefix("[?")
        .and_then(|s| s.strip_suffix('c'))
        .is_some_and(|s| s.chars().all(|c| c.is_ascii_digit() || c == ';'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decoder() {
        let mut d = Decoder::default();
        let mut got = Vec::new();
        for s in [
            "j\x1b[",
            "A\x1b]11;rgb:1616/1111/2121\x1b",
            "\\é\x1b[?62c\x04\t\x1b[Z",
            // The Kitty keyboard protocol, a modified arrow, a reply, Alt+x.
            "\x1b[13;2u\x1b[27u\x1b[99;5u\x1b[1;5A\x1b[?0u\x1bx",
            // Cmd, Shift on letters and on punctuation, every modifier at
            // once, a shifted key the terminal names.
            "\x1b[115;9u\x1b[115;10u\x1b[47;10u\x1b[106;16u\x1b[97:65;6u",
            // F1, as SS3, as CSI with Shift, and the old way; Alt+/.
            "\x1bOP\x1b[1;2P\x1b[11~\x1b[47;3u",
            "\x1b",
            "",
        ] {
            got.extend(d.feed(s.as_bytes()));
        }
        let k = |s: &str| Event::Key(s.parse().unwrap());
        let r = |s: &str| Event::Reply(s.into());
        assert_eq!(
            got,
            [
                k("j"),
                k("Up"),
                r("]11;rgb:1616/1111/2121"),
                k("é"),
                r("[?62c"),
                k("Ctrl+d"),
                k("Tab"),
                k("Shift+Tab"),
                k("Shift+Enter"),
                k("Esc"),
                k("Ctrl+c"),
                k("Ctrl+Up"),
                r("[?0u"),
                k("Alt+x"),
                k("Super+s"),
                k("Super+S"),
                k("Super+?"),
                k("Ctrl+Alt+Super+J"),
                k("Ctrl+A"),
                k("F1"),
                k("Shift+F1"),
                k("F1"),
                k("Alt+/"),
                k("Esc")
            ]
        );
        assert_eq!(
            parse_color("]11;rgb:1616/1111/2121"),
            Some((11, [0x16, 0x11, 0x21]))
        );
        assert_eq!(parse_color("]10;rgba:f/ff/fff/ffff"), Some((10, [255; 3])));
        assert_eq!(parse_color("]12;rgb:0/0/0"), None);
        assert_eq!(parse_cell_size("[6;45;20t"), Some((20, 45)));
        assert!(is_da1("[?62;22c") && !is_da1("[?62;x"));
    }

    #[test]
    fn mouse() {
        let mut d = Decoder::default();
        let m = |button, col, row, release| {
            Event::Mouse(Mouse {
                button,
                col,
                row,
                release,
            })
        };
        assert_eq!(
            d.feed(b"\x1b[<0;10;5M\x1b[<32;12;6M\x1b[<0;12;6m\x1b[<65;1;1M\x1b[<4;3;3M"),
            [
                m(0, 9, 4, false),
                m(32, 11, 5, false),
                m(0, 11, 5, true),
                m(65, 0, 0, false),
                m(0, 2, 2, false)
            ]
        );
    }

    #[test]
    fn split_utf8_and_escape() {
        let mut d = Decoder::default();
        let e = "é".as_bytes();
        assert!(d.feed(&e[..1]).is_empty());
        assert_eq!(
            d.feed(&e[1..]),
            [Event::Key(KeyInput::new('é', Mods::NONE))]
        );
        assert!(
            d.feed(b"\x1b").is_empty(),
            "waits for the rest of a sequence"
        );
        assert_eq!(
            d.feed(b""),
            [Event::Key(KeyInput::new(Key::Esc, Mods::NONE))]
        );
    }
}
