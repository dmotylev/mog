//! Text positions in an annotation being edited with vim's commands: its
//! characters, lines split at `\n`, words. Positions are char indices.

/// The start of the line holding `i`.
pub fn line_start(cs: &[char], i: usize) -> usize {
    cs[..i.min(cs.len())]
        .iter()
        .rposition(|&c| c == '\n')
        .map_or(0, |p| p + 1)
}

/// The end of the line holding `i`: its `\n`, or the text's end.
pub fn line_end(cs: &[char], i: usize) -> usize {
    let i = i.min(cs.len());
    cs[i..]
        .iter()
        .position(|&c| c == '\n')
        .map_or(cs.len(), |p| i + p)
}

/// The first character of the line holding `i` that is not a blank.
pub fn first_char(cs: &[char], i: usize) -> usize {
    let (s, e) = (line_start(cs, i), line_end(cs, i));
    (s..e).find(|&j| !cs[j].is_whitespace()).unwrap_or(e)
}

/// `n` whole lines from the one holding `i`, with the line break that ends
/// them, or else the one before, so nothing is left of them.
pub fn lines(cs: &[char], i: usize, n: usize) -> (usize, usize) {
    let s = line_start(cs, i);
    let mut e = line_end(cs, i);
    for _ in 1..n.max(1) {
        if e >= cs.len() {
            break;
        }
        e = line_end(cs, e + 1);
    }
    if e < cs.len() {
        (s, e + 1)
    } else {
        (s.saturating_sub(usize::from(s > 0)), e)
    }
}

/// What kind of character, as vim's words see it: a blank, a word's, or
/// punctuation; for WORDs, anything but blanks is a word's.
fn class(c: char, big: bool) -> u8 {
    if c.is_whitespace() {
        0
    } else if big || c.is_alphanumeric() || c == '_' {
        1
    } else {
        2
    }
}

/// `iw` (`inner`) or `aw` at `i`, `iW` or `aW` if `big`: the run of the
/// same kind of character, and for `aw` the blanks after it, or else
/// before it.
pub fn word(cs: &[char], i: usize, inner: bool, big: bool) -> Option<(usize, usize)> {
    let (ls, le) = (line_start(cs, i), line_end(cs, i));
    if i >= le {
        return None;
    }
    let k = class(cs[i], big);
    let mut s = i;
    while s > ls && class(cs[s - 1], big) == k {
        s -= 1;
    }
    let mut e = i + 1;
    while e < le && class(cs[e], big) == k {
        e += 1;
    }
    if !inner && k != 0 {
        let after = (e..le).take_while(|&j| cs[j].is_whitespace()).count();
        if after > 0 {
            e += after;
        } else {
            s -= (ls..s).rev().take_while(|&j| cs[j].is_whitespace()).count();
        }
    }
    Some((s, e))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cs(s: &str) -> Vec<char> {
        s.chars().collect()
    }

    #[test]
    fn lines_and_their_ends() {
        let t = cs("one\n  two\nthree");
        assert_eq!((line_start(&t, 6), line_end(&t, 6)), (4, 9));
        assert_eq!(first_char(&t, 4), 6);
        assert_eq!(line_end(&t, 12), 15);
        assert_eq!(lines(&t, 5, 1), (4, 10), "with its line break");
        assert_eq!(lines(&t, 12, 1), (9, 15), "the last: the break before");
        assert_eq!(lines(&t, 0, 2), (0, 10));
        assert_eq!(lines(&t, 0, 9), (0, 15), "no more than there are");
        assert_eq!(lines(&cs("only"), 1, 1), (0, 4));
    }

    #[test]
    fn words_as_objects() {
        let t = cs("say hello, world");
        assert_eq!(word(&t, 5, true, false), Some((4, 9)));
        assert_eq!(word(&t, 5, false, false), Some((3, 9)), "a comma follows");
        assert_eq!(word(&t, 12, false, false), Some((10, 16)), "blanks before");
        assert_eq!(word(&t, 0, false, false), Some((0, 4)), "blanks after");
        assert_eq!(word(&t, 5, true, true), Some((4, 10)), "a WORD");
        assert_eq!(word(&t, 3, true, false), Some((3, 4)), "the blank");
        assert_eq!(word(&cs("a\n"), 1, true, false), None, "a line's end");
    }
}
