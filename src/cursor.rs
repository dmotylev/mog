//! vim motions over a laid-out page: the cursor is a (line, column) on
//! screen, columns counted in cells. Lines `skip` says cannot hold the
//! cursor, such as those under a picture, are passed over.

use crate::layout::{Frag, Line};

/// A place on the page: line, then column.
pub type Pos = (usize, usize);

/// The columns where `l`'s cells start, with each one's first character.
fn cells_of(l: &Line) -> Vec<(usize, char)> {
    let mut col = 0;
    let mut out = Vec::new();
    for c in &l.cells {
        if c.w > 0 {
            out.push((col, c.s.chars().next().unwrap_or(' ')));
        }
        col += c.w;
    }
    out
}

/// Whether `l` shows nothing but blanks.
fn blank(l: &Line) -> bool {
    l.cells.iter().all(|c| c.s.trim().is_empty())
}

/// `col` on line `i`, moved back to the start of its cell, and not past the
/// line's last character, as vim keeps it in normal mode.
pub fn snap(f: &Frag, i: usize, col: usize) -> usize {
    let Some(l) = f.lines.get(i) else { return 0 };
    let cs = cells_of(l);
    let last = last_char(&cs).unwrap_or(0);
    cs.iter()
        .map(|&(c, _)| c)
        .take_while(|&c| c <= col)
        .last()
        .unwrap_or(0)
        .min(last)
}

/// The column of the last character that is not a blank.
fn last_char(cs: &[(usize, char)]) -> Option<usize> {
    cs.iter()
        .rev()
        .find(|(_, ch)| !ch.is_whitespace())
        .map(|&(c, _)| c)
}

/// The word under `at`, its first and last columns on the line: letters,
/// digits and _, or a run of punctuation; none on a blank.
pub fn word_at(f: &Frag, at: Pos) -> Option<(usize, usize)> {
    let cs = cells_of(f.lines.get(at.0)?);
    let k = cs.iter().rposition(|&(c, _)| c <= at.1)?;
    let c = class(cs[k].1, false);
    if c == 0 {
        return None;
    }
    let same = |j: usize| class(cs[j].1, false) == c;
    let s = (0..=k).rev().take_while(|&j| same(j)).last()?;
    let e = (k..cs.len()).take_while(|&j| same(j)).last()?;
    Some((cs[s].0, cs[e].0))
}

/// `$`: the line's last character.
pub fn line_end(f: &Frag, i: usize) -> usize {
    f.lines
        .get(i)
        .and_then(|l| last_char(&cells_of(l)))
        .unwrap_or(0)
}

/// `^`: the line's first character that is not a blank.
pub fn first_char(f: &Frag, i: usize) -> usize {
    f.lines
        .get(i)
        .and_then(|l| cells_of(l).into_iter().find(|(_, ch)| !ch.is_whitespace()))
        .map_or(0, |(c, _)| c)
}

/// `n` characters right (or left, below zero) of `at` on its line, not
/// past its first or last character.
pub fn step(f: &Frag, at: Pos, n: isize) -> usize {
    let Some(l) = f.lines.get(at.0) else { return 0 };
    let cs = cells_of(l);
    let Some(last) = cs.iter().rposition(|(_, ch)| !ch.is_whitespace()) else {
        return 0;
    };
    let here = cs.iter().rposition(|&(c, _)| c <= at.1).unwrap_or(0);
    cs[here.saturating_add_signed(n).min(last)].0
}

/// `n` lines down (or up, below zero) from `i`, over lines `skip` passes,
/// at the column `want`, as near as the line has.
pub fn lines(f: &Frag, i: usize, n: isize, want: usize, skip: &dyn Fn(usize) -> bool) -> Pos {
    let len = f.lines.len();
    if len == 0 {
        return (0, 0);
    }
    let mut at = i.min(len - 1);
    let mut left = n.unsigned_abs();
    while left > 0 {
        let next = if n > 0 {
            (at + 1..len).find(|&k| !skip(k))
        } else {
            (0..at).rev().find(|&k| !skip(k))
        };
        let Some(k) = next else { break };
        at = k;
        left -= 1;
    }
    (at, snap(f, at, want))
}

/// What kind of character: 0 a blank, 1 a word's (letters, digits and _,
/// or anything but blanks for WORDs), 2 punctuation, 3 an empty line,
/// which vim stops at as at a word.
fn class(ch: char, big: bool) -> u8 {
    if ch == '\n' {
        3
    } else if ch.is_whitespace() {
        0
    } else if big || ch.is_alphanumeric() || ch == '_' {
        1
    } else {
        2
    }
}

/// The page as one run of characters, as vim's word motions see it: each
/// line's, then a line break, which is a blank, or for a blank line a stop
/// of its own.
fn run(f: &Frag, skip: &dyn Fn(usize) -> bool) -> Vec<(Pos, char)> {
    let mut out = Vec::new();
    for (i, l) in f.lines.iter().enumerate() {
        if skip(i) {
            continue;
        }
        if blank(l) {
            out.push(((i, 0), '\n'));
            continue;
        }
        let cs = cells_of(l);
        let end = cs.last().map_or(0, |&(c, _)| c + 1);
        out.extend(cs.into_iter().map(|(c, ch)| ((i, c), ch)));
        out.push(((i, end), ' '));
    }
    out
}

/// Where `at` is in `run`: the first place at or after it.
fn index(run: &[(Pos, char)], at: Pos) -> usize {
    run.partition_point(|&(p, _)| p < at)
        .min(run.len().saturating_sub(1))
}

/// A place the cursor can rest on: not a line's end, which is only a break.
fn rest(run: &[(Pos, char)], k: usize) -> Pos {
    let (p, ch) = run[k];
    if ch == ' ' && k > 0 && run[k - 1].0.0 == p.0 && run.get(k + 1).is_none_or(|n| n.0.0 != p.0) {
        run[k - 1].0
    } else {
        p
    }
}

/// `w` (or `W`, if `big`): the start of the next word.
pub fn word(f: &Frag, at: Pos, big: bool, skip: &dyn Fn(usize) -> bool) -> Pos {
    let r = run(f, skip);
    if r.is_empty() {
        return at;
    }
    let mut k = index(&r, at);
    let c0 = class(r[k].1, big);
    // Over the rest of this word, then over blanks, to the next one or to
    // an empty line.
    if c0 != 0 {
        while k + 1 < r.len() && class(r[k + 1].1, big) == c0 && c0 != 3 {
            k += 1;
        }
        k += 1;
    }
    while k < r.len() && class(r[k].1, big) == 0 {
        k += 1;
    }
    rest(&r, k.min(r.len() - 1))
}

/// `e` (or `E`): the end of this word, or of the next one if at an end.
pub fn word_end(f: &Frag, at: Pos, big: bool, skip: &dyn Fn(usize) -> bool) -> Pos {
    let r = run(f, skip);
    if r.is_empty() {
        return at;
    }
    let mut k = index(&r, at) + 1;
    while k < r.len() && matches!(class(r[k].1, big), 0 | 3) {
        k += 1;
    }
    if k >= r.len() {
        return rest(&r, r.len() - 1);
    }
    let c = class(r[k].1, big);
    while k + 1 < r.len() && class(r[k + 1].1, big) == c {
        k += 1;
    }
    rest(&r, k)
}

/// `b` (or `B`): the start of this word, or of the one before if at a start.
pub fn word_back(f: &Frag, at: Pos, big: bool, skip: &dyn Fn(usize) -> bool) -> Pos {
    let r = run(f, skip);
    if r.is_empty() {
        return at;
    }
    let mut k = index(&r, at);
    if k == 0 {
        return r[0].0;
    }
    k -= 1;
    while k > 0 && class(r[k].1, big) == 0 {
        k -= 1;
    }
    let c = class(r[k].1, big);
    if c != 3 {
        while k > 0 && class(r[k - 1].1, big) == c {
            k -= 1;
        }
    }
    r[k].0
}

/// `}` or `{`: the next blank line below, or above, or the page's end.
pub fn paragraph(f: &Frag, i: usize, down: bool, skip: &dyn Fn(usize) -> bool) -> Pos {
    let len = f.lines.len();
    if len == 0 {
        return (0, 0);
    }
    let text = |k: usize| !skip(k) && !blank(&f.lines[k]);
    let line = if down {
        // Past blanks, then through the paragraph to the blank after it.
        let start = (i + 1..len).find(|&k| text(k)).unwrap_or(len - 1);
        (start..len)
            .find(|&k| !text(k) && !skip(k))
            .unwrap_or(len - 1)
    } else {
        let start = (0..i).rev().find(|&k| text(k)).unwrap_or(0);
        (0..start)
            .rev()
            .find(|&k| !text(k) && !skip(k))
            .unwrap_or(0)
    };
    (line, 0)
}

/// `f`, `F`, `t` or `T` for `ch` on line `at.0`: forward or back, onto it
/// or up to it. None if the line has no such character there.
pub fn find(f: &Frag, at: Pos, ch: char, forward: bool, till: bool) -> Option<usize> {
    let cs = cells_of(f.lines.get(at.0)?);
    let here = cs.iter().position(|&(c, _)| c >= at.1)?;
    if forward {
        // `t` right before the character does not stay put: it looks on.
        let from = here + 1 + usize::from(till);
        let k = (from..cs.len()).find(|&k| cs[k].1 == ch)?;
        Some(cs[if till { k - 1 } else { k }].0)
    } else {
        let to = here.checked_sub(usize::from(till))?;
        let k = (0..to).rev().find(|&k| cs[k].1 == ch)?;
        Some(cs[if till { k + 1 } else { k }].0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{Style, cells};

    fn page(text: &str) -> Frag {
        Frag {
            lines: text
                .lines()
                .map(|l| Line {
                    cells: cells(l, &Style::default()),
                    ..Line::default()
                })
                .collect(),
            ..Frag::default()
        }
    }

    const NO: &dyn Fn(usize) -> bool = &|_| false;

    #[test]
    fn words_as_vim_has_them() {
        let f = page("foo.bar baz\n\n  qux");
        // w: over a word, over punctuation, across a line, to an empty one.
        assert_eq!(word(&f, (0, 0), false, NO), (0, 3));
        assert_eq!(word(&f, (0, 3), false, NO), (0, 4));
        assert_eq!(word(&f, (0, 4), false, NO), (0, 8));
        assert_eq!(word(&f, (0, 8), false, NO), (1, 0), "an empty line");
        assert_eq!(word(&f, (1, 0), false, NO), (2, 2));
        // W: anything but blanks is one word.
        assert_eq!(word(&f, (0, 0), true, NO), (0, 8));
        // e and b.
        assert_eq!(word_end(&f, (0, 0), false, NO), (0, 2));
        assert_eq!(word_end(&f, (0, 2), false, NO), (0, 3));
        assert_eq!(word_end(&f, (0, 0), true, NO), (0, 6));
        assert_eq!(word_back(&f, (2, 2), false, NO), (1, 0));
        assert_eq!(word_back(&f, (0, 8), false, NO), (0, 4));
        assert_eq!(word_back(&f, (0, 8), true, NO), (0, 0));
        // The last word stays at the end.
        assert_eq!(word(&f, (2, 2), false, NO), (2, 4));
    }

    #[test]
    fn lines_and_their_ends() {
        let f = page("  one two  \nx\nlonger line");
        assert_eq!(first_char(&f, 0), 2);
        assert_eq!(line_end(&f, 0), 8, "trailing blanks are not the end");
        assert_eq!(snap(&f, 0, 40), 8);
        // j keeps the column it wants, as near as a line has it.
        assert_eq!(lines(&f, 0, 1, 6, NO), (1, 0));
        assert_eq!(lines(&f, 0, 2, 6, NO), (2, 6));
        assert_eq!(lines(&f, 2, -5, 6, NO), (0, 6));
        // Over lines that cannot hold the cursor.
        assert_eq!(lines(&f, 0, 1, 0, &|i| i == 1), (2, 0));
    }

    #[test]
    fn paragraphs_and_finds() {
        let f = page("a\nb\n\nc\nd\n\ne");
        assert_eq!(paragraph(&f, 0, true, NO), (2, 0));
        assert_eq!(paragraph(&f, 2, true, NO), (5, 0));
        assert_eq!(paragraph(&f, 5, true, NO), (6, 0), "the page's end");
        assert_eq!(paragraph(&f, 4, false, NO), (2, 0));
        let f = page("a,b,c");
        assert_eq!(find(&f, (0, 0), ',', true, false), Some(1));
        assert_eq!(find(&f, (0, 0), 'c', true, true), Some(3));
        assert_eq!(find(&f, (0, 3), ',', true, true), None, "t stays if next");
        assert_eq!(find(&f, (0, 4), 'a', false, false), Some(0));
        assert_eq!(find(&f, (0, 4), 'a', false, true), Some(1));
        assert_eq!(find(&f, (0, 0), 'z', true, false), None);
        let f = page("say hello_1, world");
        assert_eq!(word_at(&f, (0, 6)), Some((4, 10)), "a word");
        assert_eq!(word_at(&f, (0, 11)), Some((11, 11)), "punctuation");
        assert_eq!(word_at(&f, (0, 3)), None, "a blank");
    }
}
