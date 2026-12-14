//! Comments on passages of a file, shown as bands under them until they
//! are pasted into the agent's pane.
//!
//! A comment remembers the text it is about, not a screen position, and is
//! found again on every layout: in the page or the source view, at any
//! width, and after the file changes. Matching looks only at letters and
//! digits, so wrapping, Markdown syntax, table rules and tabs do not matter.

use crate::layout::{Frag, Line, Style, cells, wrap};

#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    /// The text it is about, as copied.
    pub quote: String,
    pub text: String,
    /// The Markdown block it was made in, to tell repeated text apart.
    pub block: usize,
    /// Which time the quote comes in that block, from 0.
    pub nth: usize,
}

/// A stretch of a page, from its first to its last (line, column).
pub type Stretch = ((usize, usize), (usize, usize));

/// Where a note sits on a laid-out page.
#[derive(Clone, Debug, PartialEq)]
pub struct Spot {
    /// The line its band goes under.
    pub after: usize,
    /// The quoted text, first and last (line, column), if it was found.
    pub quote: Option<Stretch>,
    /// The stretches it covers: one, or more for a table column, whose
    /// cells have the rest of their rows between them.
    pub parts: Vec<Stretch>,
}

/// Which time `quote`, picked from `start` on and ending in `block`, comes
/// there: how many times it ends in that block before.
pub fn nth(
    f: &Frag,
    quote: &str,
    start: (usize, usize),
    block: usize,
    block_of: &dyn Fn(usize) -> usize,
) -> usize {
    let needle = norm(quote);
    if needle.is_empty() {
        return 0;
    }
    let (hay, at) = page_text(f);
    let cell = |byte: usize| {
        let k = at.partition_point(|&(b, _, _)| b < byte);
        (at[k].1, at[k].2)
    };
    hay.match_indices(needle.as_str())
        .map(|(s, m)| (cell(s), cell(s + m.len() - 1)))
        .filter(|&(a, e)| block_of(e.0) == block && a < start)
        .count()
}

/// Letters and digits only, lowercased.
fn norm(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Finds `note` on page `f`; `block_of` gives the Markdown block of a line.
/// The letters and digits of a page, lowercased, each with the (byte, line,
/// column) it came from. mog's own lines, bands and flips, are left out.
fn page_text(f: &Frag) -> (String, Vec<(usize, usize, usize)>) {
    // The page's letters and digits, each with the cell it came from.
    let mut hay = String::new();
    let mut at = Vec::new();
    // Those of line `i` between screen columns `from` and `to`.
    let mut read = |i: usize, from: usize, to: usize| {
        let mut col = 0;
        for c in &f.lines[i].cells {
            // Text shown as removed since the last read is not the file's,
            // nor are mog's own lines.
            if !c.st.removed && !f.lines[i].band && !f.lines[i].flip && (from..to).contains(&col) {
                for ch in c.s.chars().filter(|c| c.is_alphanumeric()) {
                    for low in ch.to_lowercase() {
                        at.push((hay.len(), i, col));
                        hay.push(low);
                    }
                }
            }
            col += c.w;
        }
    };
    // A table row over several lines is read cell by cell, as it is in the
    // file, not line by line.
    // Its first line: how many lines it takes, and the table's columns.
    type Row<'a> = (usize, &'a [(usize, usize)]);
    let rows: std::collections::HashMap<usize, Row> = f
        .tables
        .iter()
        .flat_map(|t| {
            t.rows
                .iter()
                .filter(|r| r.1 > 1)
                .map(move |&(r, h)| (t.line + r, (h, t.cols.as_slice())))
        })
        .collect();
    let mut i = 0;
    while i < f.lines.len() {
        match rows.get(&i) {
            Some(&(h, cols)) => {
                for &(a, b) in cols {
                    for k in i..i + h {
                        read(k, a, b);
                    }
                }
                i += h;
            }
            None => {
                read(i, 0, usize::MAX);
                i += 1;
            }
        }
    }
    (hay, at)
}

pub fn locate(f: &Frag, note: &Note, block_of: &dyn Fn(usize) -> usize) -> Spot {
    let (hay, at) = page_text(f);
    let cell = |byte: usize| {
        let k = at.partition_point(|&(b, _, _)| b < byte);
        (at[k].1, at[k].2)
    };
    let needle = norm(&note.quote);
    let chars: Vec<char> = needle.chars().collect();
    // The whole quote, or failing that its end or its start, nearest to
    // the block it was made in.
    let tries = [
        needle.clone(),
        chars[chars.len().saturating_sub(24)..].iter().collect(),
        chars[..chars.len().min(24)].iter().collect(),
    ];
    // The (first, last) cells of `len` bytes of `hay` from `s`.
    let span = |s: usize, len: usize| {
        let last = s + hay[s..s + len].char_indices().last().map_or(0, |(k, _)| k);
        (cell(s), cell(last))
    };
    // The stretches `len` bytes of `hay` from `s` cover, line by line, when
    // they were read out of page order, from the cells of a table row.
    let lines_of = |s: usize, len: usize| -> Option<Vec<Stretch>> {
        let k = at.partition_point(|&(b, _, _)| b < s);
        let cs: Vec<(usize, usize)> = at[k..]
            .iter()
            .take_while(|&&(b, _, _)| b < s + len)
            .map(|&(_, l, c)| (l, c))
            .collect();
        if cs.windows(2).all(|w| w[0] <= w[1]) {
            return None;
        }
        let mut by: std::collections::BTreeMap<usize, (usize, usize)> = Default::default();
        for (l, c) in cs {
            let e = by.entry(l).or_insert((c, c));
            e.0 = e.0.min(c);
            e.1 = e.1.max(c);
        }
        Some(by.into_iter().map(|(l, (a, b))| ((l, a), (l, b))).collect())
    };
    // The quote's own time in its block, when there are enough; else the
    // one nearest to that block.
    let nearest = |n: &str, nth: Option<usize>| {
        // A quote of no letters or digits, such as "?", is found nowhere:
        // the empty string would match everywhere, past the end too.
        if n.is_empty() {
            return None;
        }
        let all: Vec<_> = hay
            .match_indices(n)
            .map(|(s, m)| (span(s, m.len()), lines_of(s, m.len())))
            .collect();
        nth.and_then(|k| {
            all.iter()
                .filter(|((_, e), _)| block_of(e.0) == note.block)
                .nth(k)
                .cloned()
        })
        .or_else(|| {
            all.into_iter()
                .min_by_key(|((a, _), _)| block_of(a.0).abs_diff(note.block))
        })
        .map(|(q, ls)| match ls {
            // Out of page order: from its first line to its last.
            Some(ls) => ((ls[0].0, ls[ls.len() - 1].1), Some(ls)),
            None => (q, None),
        })
    };
    // Each line of the quote in turn, as a table column is on the page.
    let pieces = || {
        let lines: Vec<String> = note
            .quote
            .lines()
            .map(norm)
            .filter(|l| !l.is_empty())
            .collect();
        if lines.len() < 2 {
            return None;
        }
        hay.match_indices(lines[0].as_str())
            .filter_map(|(s0, m)| {
                let mut out = vec![(s0, m.len())];
                for l in &lines[1..] {
                    let from = out.last().map_or(0, |&(s, n)| s + n);
                    let s = from + hay[from..].find(l.as_str())?;
                    out.push((s, l.len()));
                }
                Some(out.iter().map(|&(s, n)| span(s, n)).collect::<Vec<_>>())
            })
            .min_by_key(|p| block_of(p[0].0.0).abs_diff(note.block))
    };
    let mut parts = Vec::new();
    let mut keep = |(q, ls): (Stretch, Option<Vec<Stretch>>)| {
        parts.extend(ls.into_iter().flatten());
        q
    };
    let found = match nearest(&needle, Some(note.nth)).filter(|_| !needle.is_empty()) {
        Some(q) => Some(keep(q)),
        None => match pieces() {
            Some(p) => {
                parts = p;
                Some((parts[0].0, parts[parts.len() - 1].1))
            }
            None => tries[1..]
                .iter()
                .filter(|n| !n.is_empty())
                .find_map(|n| nearest(n, None))
                .map(keep),
        },
    };
    if parts.is_empty() {
        parts.extend(found);
    }
    // Matched on letters and digits, it leaves out the punctuation the
    // quote starts or ends with, as the dashes of "--font": take it in.
    let edge = |rev: bool| {
        let cs: Vec<char> = note.quote.trim().chars().collect();
        let it: Box<dyn Iterator<Item = &char>> = if rev {
            Box::new(cs.iter().rev())
        } else {
            Box::new(cs.iter())
        };
        it.take_while(|c| !c.is_alphanumeric() && !c.is_whitespace())
            .count()
    };
    let found = found.map(|(a, e)| {
        (
            widen(f, a, edge(false), false),
            widen(f, e, edge(true), true),
        )
    });
    if let Some((a, e)) = found
        && !parts.is_empty()
    {
        let k = parts.len() - 1;
        parts[0].0 = a;
        parts[k].1 = e;
    }
    let after = match found {
        Some((_, end)) => end.0,
        // Gone: under the end of its block, or of the page.
        None => (0..f.lines.len())
            .rev()
            .find(|&i| block_of(i) <= note.block && !f.lines[i].plain().trim().is_empty())
            .unwrap_or(f.lines.len().saturating_sub(1)),
    };
    Spot {
        after: below(f, after),
        quote: found,
        parts,
    }
}

/// Position `at` moved over up to `n` punctuation cells next to it on its
/// line: back, or forward with `fwd`.
fn widen(f: &Frag, at: (usize, usize), n: usize, fwd: bool) -> (usize, usize) {
    let Some(line) = f.lines.get(at.0) else {
        return at;
    };
    // Each cell's column, and whether it is punctuation.
    let mut col = 0;
    let cols: Vec<(usize, bool)> = line
        .cells
        .iter()
        .map(|c| {
            let x = col;
            col += c.w;
            let p = !c.st.tag
                && c.s
                    .chars()
                    .all(|ch| !ch.is_alphanumeric() && !ch.is_whitespace());
            (x, p && !c.s.is_empty())
        })
        .collect();
    let Some(k) = cols.iter().position(|&(x, _)| x == at.1) else {
        return at;
    };
    let mut k = k;
    for _ in 0..n {
        let next = if fwd {
            k.checked_add(1)
        } else {
            k.checked_sub(1)
        };
        match next.and_then(|j| cols.get(j).map(|c| (j, c.1))) {
            Some((j, true)) => k = j,
            _ => break,
        }
    }
    (at.0, cols[k].0)
}

/// The line a band can go under: a table or picture is not split.
fn below(f: &Frag, i: usize) -> usize {
    for t in &f.tables {
        if (t.line..t.line + t.lines).contains(&i) {
            return t.line + t.lines - 1;
        }
    }
    for p in &f.images {
        if (p.line..p.line + p.rows).contains(&i) {
            return p.line + p.rows - 1;
        }
    }
    i
}

/// Spaces at the left of a band's text.
const MARGIN: usize = 2;

/// A comment's number, in superscript.
pub fn sup(n: usize) -> String {
    const DIGITS: [char; 10] = ['⁰', '¹', '²', '³', '⁴', '⁵', '⁶', '⁷', '⁸', '⁹'];
    n.to_string()
        .bytes()
        .map(|d| DIGITS[(d - b'0') as usize])
        .collect()
}

/// Puts `label` in front of the stretch from `start` to `end`, or after
/// it where there is no room in front. It goes into spaces already there
/// in a table or a full line, or in a table cell pushes the cell's text
/// into the padding at its end; and not into pictures. Gives the line and
/// column from which it pushed the rest of the line along, and how far.
pub fn tag(
    f: &mut Frag,
    start: (usize, usize),
    end: (usize, usize),
    label: &str,
    w: usize,
) -> Option<(usize, usize, usize)> {
    let st = Style {
        tag: true,
        hilite: true,
        ..Style::default()
    };
    let new = cells(label, &st);
    let lw = crate::layout::width(&new);
    let in_any = |f: &Frag, i: usize| {
        let picture = f
            .images
            .iter()
            .any(|p| (p.line..p.line + p.rows).contains(&i));
        let table = f
            .tables
            .iter()
            .any(|t| (t.line..t.line + t.lines).contains(&i));
        (picture, table)
    };
    // The index of the cell at column `col` of `ln`.
    let at = |ln: &Line, col: usize| {
        let mut x = 0;
        ln.cells.iter().position(|c| {
            let here = x == col;
            x += c.w;
            here
        })
    };
    let blank = |c: &crate::layout::Cell| c.s == " " && c.w == 1 && !c.st.tag;
    // In front.
    let (picture, table) = in_any(f, start.0);
    if !picture
        && let Some(ln) = f.lines.get_mut(start.0)
        && let Some(k) = at(ln, start.1)
    {
        let room = crate::layout::width(&ln.cells) + lw <= w;
        let spaces = ln.cells[..k].iter().rev().take_while(|c| blank(c)).count();
        if spaces >= lw && (table || !room) {
            ln.cells.splice(k - lw..k, new);
            return None;
        }
        if room && !table {
            ln.cells.splice(k..k, new);
            return Some((start.0, start.1, lw));
        }
        if table {
            // Pushed along within its cell, which gives back as much of the
            // padding at its end, so the rules stay where they are.
            let end = ln.cells[k..]
                .iter()
                .position(|c| c.st.line)
                .map_or(ln.cells.len(), |p| k + p);
            let pad = ln.cells[k..end]
                .iter()
                .rev()
                .take_while(|c| blank(c))
                .count();
            if pad >= lw {
                ln.cells.drain(end - lw..end);
                ln.cells.splice(k..k, new);
                return None;
            }
        }
    }
    // After.
    let (picture, table) = in_any(f, end.0);
    if picture {
        return None;
    }
    let ln = f.lines.get_mut(end.0)?;
    let k = at(ln, end.1)?;
    let after = k + 1;
    let room = crate::layout::width(&ln.cells) + lw <= w;
    let spaces = ln.cells[after..].iter().take_while(|c| blank(c)).count();
    if spaces >= lw && (table || !room) {
        ln.cells.splice(after..after + lw, new);
        None
    } else if room && (!table || after + spaces == ln.cells.len()) {
        // In a table, only at the end of the line, past its edge.
        let col = crate::layout::width(&ln.cells[..after]);
        ln.cells.splice(after..after, new);
        Some((end.0, col, lw))
    } else {
        None
    }
}

#[cfg(test)]
/// A band of `w` columns showing `text`, numbered `label`, with a cursor
/// at char `cursor` while it is being edited. `src` is what its lines say
/// they belong to. An empty band being edited shows `hint`.
pub fn band(
    text: &str,
    label: &str,
    w: usize,
    cursor: Option<usize>,
    src: usize,
    hint: &str,
) -> Vec<Line> {
    band_rows(text, label, w, cursor, src, hint).0
}

/// Which characters of an annotation a row of its band shows: the first
/// and one past the last, and the column of each.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    pub start: usize,
    pub end: usize,
    pub cols: Vec<(usize, usize)>,
    /// The column the text starts at, past the number.
    pub lead: usize,
}

/// `band`, with where each row's characters are in `text`.
pub fn band_rows(
    text: &str,
    label: &str,
    w: usize,
    cursor: Option<usize>,
    src: usize,
    hint: &str,
) -> (Vec<Line>, Vec<Row>) {
    let mut map = Vec::new();
    let st = Style {
        band: true,
        ..Style::default()
    };
    // The number, then the text, indented past it on every row.
    let first = if label.is_empty() {
        " ".repeat(MARGIN)
    } else {
        format!(" {label} ")
    };
    let indent = first.chars().count();
    let placeholder = cursor.is_some() && text.is_empty();
    let mut out = Vec::new();
    let mut k = 0; // chars before this paragraph
    for para in text.split('\n') {
        let n = para.chars().count();
        let mut cs: Vec<_> = para
            .chars()
            .enumerate()
            .flat_map(|(j, ch)| {
                let mut c = cells(&ch.to_string(), &st);
                if cursor == Some(k + j) {
                    for c in &mut c {
                        c.st.cursor = true;
                    }
                }
                c
            })
            .collect();
        // Wrapping drops spaces at the end, but while typing they matter:
        // they go back on after, as does the cursor at the very end.
        let trail: Vec<_> = {
            let t = cs.iter().rev().take_while(|c| c.s == " ").count();
            cs[cs.len() - t..].to_vec()
        };
        let end_cursor = cursor == Some(k + n);
        if placeholder {
            cs.extend(crate::layout::hint_cells(hint, &st));
        }
        let text_w = w.saturating_sub(indent + MARGIN).max(1);
        let mut rows = if cs.is_empty() {
            vec![Vec::new()]
        } else {
            wrap(&cs, text_w)
        };
        if !trail.is_empty() {
            let last = rows.last_mut().expect("one row at least");
            while last.last().is_some_and(|c| c.s == " ") {
                last.pop();
            }
            if crate::layout::width(last) + trail.len() <= text_w {
                last.extend(trail);
            } else {
                rows.push(trail);
            }
        }
        if end_cursor {
            let c = cells(
                " ",
                &Style {
                    cursor: true,
                    ..st.clone()
                },
            );
            let last = rows.last_mut().expect("one row at least");
            if placeholder {
                last.splice(0..0, c);
            } else if crate::layout::width(last) < text_w {
                last.extend(c);
            } else {
                rows.push(c);
            }
        }
        // The cells in order are the paragraph's characters, less spaces
        // where a row broke, then perhaps the cursor after its end.
        let chars: Vec<char> = para.chars().collect();
        let mut j = 0;
        for row in rows {
            let lead = if out.is_empty() {
                first.clone()
            } else {
                " ".repeat(indent)
            };
            let mut r = Row {
                start: k + j,
                lead: indent,
                ..Row::default()
            };
            let mut col = indent;
            for c in &row {
                let ch = c.s.chars().next().unwrap_or(' ');
                if !c.st.dim {
                    while j < n && chars[j] != ch && chars[j].is_whitespace() {
                        j += 1;
                    }
                }
                if placeholder || c.st.dim {
                    r.cols.push((col, k));
                } else if j < n && chars[j] == ch {
                    r.cols.push((col, k + j));
                    j += 1;
                } else {
                    r.cols.push((col, k + n));
                }
                col += c.w;
            }
            r.end = k + j;
            if let Some(&(_, i)) = r.cols.first() {
                r.start = i;
            }
            map.push(r);
            let mut ln = cells(&lead, &st);
            ln.extend(row);
            out.push(Line {
                cells: ln,
                src,
                fill: true,
                fill_w: w,
                band: true,
                ..Line::default()
            });
        }
        if let Some(last) = map.last_mut() {
            last.end = k + n;
        }
        k += n + 1;
    }
    (out, map)
}

/// Inserts bands, each under its line, keeping pictures and tables where
/// their lines go. Gives where each band starts, in order of `bands`, and
/// where each old line went.
pub fn insert(f: &mut Frag, bands: Vec<(usize, Vec<Line>)>) -> (Vec<usize>, Vec<usize>) {
    let mut order: Vec<usize> = (0..bands.len()).collect();
    order.sort_by_key(|&k| bands[k].0);
    let mut starts = vec![0; bands.len()];
    let mut bands: Vec<Option<(usize, Vec<Line>)>> = bands.into_iter().map(Some).collect();
    let old = std::mem::take(&mut f.lines);
    let mut shift = Vec::with_capacity(old.len());
    let mut next = order.iter().peekable();
    for (i, ln) in old.into_iter().enumerate() {
        shift.push(f.lines.len());
        f.lines.push(ln);
        while let Some(&&k) = next.peek()
            && bands[k].as_ref().is_some_and(|b| b.0 == i)
        {
            next.next();
            let (_, lines) = bands[k].take().expect("each band once");
            starts[k] = f.lines.len();
            f.lines.extend(lines);
        }
    }
    let moved = |l: usize| shift.get(l).copied().unwrap_or(l);
    for p in &mut f.images {
        p.line = moved(p.line);
    }
    for t in &mut f.tables {
        t.line = moved(t.line);
    }
    (starts, shift)
}

/// The text pasted into the agent's pane for one file's notes, each with
/// the source lines it is about. Where comes first and a blank line ends
/// the quote: in Markdown, as agents such as Codex render it, a line right
/// after a quote is still part of it.
pub fn prompt(file: &str, notes: &[(&Note, Option<(usize, usize)>)]) -> String {
    let mut out = format!("Annotations on {file}:\n");
    for (n, lines) in notes {
        out.push('\n');
        match lines {
            Some((a, b)) if a == b => out.push_str(&format!("Line {a}:\n")),
            Some((a, b)) => out.push_str(&format!("Lines {a}–{b}:\n")),
            None => out.push_str("No longer in the file:\n"),
        }
        for l in n.quote.lines() {
            out.push_str(&format!("> {}\n", l.replace('\t', " | ")));
        }
        out.push('\n');
        out.push_str(n.text.trim_end());
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{Layouter, source_frag};

    fn page(src: &str, w: usize) -> Frag {
        Layouter {
            src,
            hooks: None,
            centre: false,
        }
        .layout(w)
    }

    fn note(quote: &str, block: usize) -> Note {
        Note {
            quote: quote.into(),
            text: "why?".into(),
            block,
            nth: 0,
        }
    }

    const SRC: &str = "# Plan\n\nShip the **parser** first, then the cache. \
        The cache is easy.\n\n| a | b |\n|---|---|\n| one | two |\n\nThe cache is easy.\n";

    #[test]
    fn found_at_any_width_and_in_the_source() {
        let n = note("parser first, then the", 1);
        for w in [80, 20] {
            let f = page(SRC, w);
            let s = locate(&f, &n, &|i| f.lines[i].src);
            let ((l0, _), (l1, _)) = s.quote.unwrap();
            assert!(f.lines[l0].plain().contains("parser"), "{w}");
            assert!(f.lines[l1].plain().contains("the"), "{w}");
            assert_eq!(s.after, l1);
        }
        let f = source_frag(SRC, 80);
        let starts = crate::layout::block_starts(SRC);
        let s = locate(&f, &n, &|i| {
            starts
                .iter()
                .rposition(|&st| st <= f.lines[i].src)
                .unwrap_or(0)
        });
        assert_eq!(s.quote.unwrap().0.0, 2, "the source line with **parser**");
    }

    #[test]
    fn repeated_text_goes_to_its_own_block_and_tables_stay_whole() {
        let f = page(SRC, 80);
        let block = |i: usize| f.lines[i].src;
        let first = locate(&f, &note("The cache is easy.", 1), &block);
        let last = locate(&f, &note("The cache is easy.", 3), &block);
        assert_eq!(block(first.after), 1);
        assert_eq!(block(last.after), 3);
        let t = &f.tables[0];
        let cell = locate(&f, &note("one\ttwo", 2), &block);
        assert_eq!(cell.after, t.line + t.lines - 1, "under the table");
        let gone = locate(&f, &note("not there at all", 2), &block);
        assert_eq!((gone.quote, gone.after), (None, t.line + t.lines - 1));
    }

    #[test]
    fn the_same_words_twice_in_a_block_are_told_apart() {
        let src = "DNS-01 validation needs certificate access and would\n\
                   require DNS provider credentials from the team that\n\
                   manages DNS.\n";
        let f = page(src, 60);
        let block = |i: usize| f.lines[i].src;
        // Where "DNS" comes, in page order.
        let dns: Vec<(usize, usize)> = (0..f.lines.len())
            .flat_map(|l| {
                let t = f.lines[l].plain();
                t.match_indices("DNS")
                    .map(|(b, _)| (l, t[..b].chars().count()))
                    .collect::<Vec<_>>()
            })
            .collect();
        assert_eq!(dns.len(), 3, "{dns:?}");
        let (first, second, third) = (dns[0], dns[1], dns[2]);
        // Picking the second, then the third.
        let k = nth(&f, "DNS", second, 0, &block);
        assert_eq!(k, 1);
        let spot = locate(
            &f,
            &Note {
                nth: k,
                ..note("DNS", 0)
            },
            &block,
        );
        assert_eq!(spot.quote.unwrap().0, second);
        let k = nth(&f, "DNS", third, 0, &block);
        assert_eq!(
            locate(
                &f,
                &Note {
                    nth: k,
                    ..note("DNS", 0)
                },
                &block
            )
            .quote
            .unwrap()
            .0,
            third
        );
        assert_eq!(locate(&f, &note("DNS", 0), &block).quote.unwrap().0, first);
        // Fewer times than it was: the nearest, as before.
        let spot = locate(
            &f,
            &Note {
                nth: 5,
                ..note("DNS", 0)
            },
            &block,
        );
        assert_eq!(spot.quote.unwrap().0, first);
    }

    #[test]
    fn band_rows_say_which_characters_they_show() {
        // "one two three" wraps at 9 columns of text: 2 lead, 2 margin.
        let (lines, rows) = band_rows("one two three\n\nend", "¹", 13, None, 0, "");
        assert_eq!(lines.len(), rows.len());
        let shown = |r: &Row| r.cols.iter().map(|&(_, i)| i).collect::<Vec<_>>();
        assert_eq!(rows[0].start, 0);
        assert_eq!(rows[0].cols[0], (3, 0), "after the label");
        assert_eq!(shown(&rows[0]), (0..7).collect::<Vec<_>>());
        assert_eq!(rows[1].cols[0].1, 8, "the space at the break is skipped");
        assert_eq!((rows[1].start, rows[1].end), (8, 13));
        assert!(
            rows[2].cols.is_empty() && rows[2].start == 14,
            "an empty line"
        );
        assert_eq!(rows[2].lead, 3, "its text would start past the number");
        assert_eq!(shown(&rows[3]), [15, 16, 17]);
        // The cursor after the end maps to the end.
        let (_, rows) = band_rows("ab", "", 30, Some(2), 0, "");
        assert_eq!(rows[0].cols.last(), Some(&(MARGIN + 2, 2)));
    }

    #[test]
    fn bands_go_in_and_move_what_follows() {
        let mut f = page(SRC, 80);
        let t0 = f.tables[0].line;
        let b = band("first\nsecond", "", 30, Some(5), 1, "");
        assert_eq!(b.len(), 2);
        assert!(b[0].cells.iter().any(|c| c.st.cursor), "cursor after first");
        // Typed spaces show, with the cursor after them.
        let typed = band("ab  ", "", 30, Some(4), 0, "");
        let row: String = typed[0].cells.iter().map(|c| c.s.as_str()).collect();
        assert_eq!(row, format!("{}ab   ", " ".repeat(MARGIN)));
        assert!(typed[0].cells.last().unwrap().st.cursor);
        let typed = band("ab  x", "", 30, Some(2), 0, "");
        assert!(typed[0].cells[MARGIN + 2].st.cursor, "on the first space");
        let (starts, shift) = insert(&mut f, vec![(2, b)]);
        assert_eq!(starts, [3]);
        assert!(f.lines[3].band && f.lines[4].band);
        assert_eq!(f.tables[0].line, t0 + 2);
        assert_eq!((shift[2], shift[3]), (2, 5));
    }

    #[test]
    fn the_prompt_quotes_and_says_where() {
        let a = note("Ship it\nnow", 0);
        let b = note("x\ty", 0);
        let p = prompt("/p/plan.md", &[(&a, Some((3, 4))), (&b, None)]);
        assert_eq!(
            p,
            "Annotations on /p/plan.md:\n\nLines 3–4:\n> Ship it\n> now\n\nwhy?\n\n\
             No longer in the file:\n> x | y\n\nwhy?\n"
        );
    }

    #[test]
    fn numbers_go_in_front_of_the_text() {
        assert_eq!((sup(1), sup(12)), ("¹".to_string(), "¹²".to_string()));
        let mut f = page(SRC, 80);
        let find = |f: &Frag, t: &str| {
            let i = f.lines.iter().position(|l| l.plain().contains(t)).unwrap();
            let p = f.lines[i].plain();
            (i, p[..p.find(t).unwrap()].chars().count())
        };
        let (ship, col) = find(&f, "parser");
        let end = (ship, col + 5);
        assert_eq!(tag(&mut f, (ship, col), end, "¹", 80), Some((ship, col, 1)));
        assert!(f.lines[ship].plain().contains("the ¹parser first"));
        // In a table, into the space in front, moving nothing.
        let (one, col) = find(&f, "one");
        let before = f.lines[one].plain();
        assert_eq!(tag(&mut f, (one, col), (one, col + 2), "²", 80), None);
        let after = f.lines[one].plain();
        assert!(after.contains("²one"), "{after}");
        assert_eq!(after.chars().count(), before.chars().count());
        // A full line: into a space in front, else after the end.
        let full = f.lines[ship].plain();
        let w = crate::layout::width(&f.lines[ship].cells);
        assert_eq!(tag(&mut f, (ship, 0), (ship, 3), "³", w), None);
        assert_eq!(f.lines[ship].plain(), full.replacen("Ship ", "Ship³", 1));
        let (_, col) = find(&f, "first");
        assert_eq!(tag(&mut f, (ship, col), (ship, col + 4), "⁴", w), None);
        assert!(f.lines[ship].plain().contains("¹parser⁴first"));
    }

    #[test]
    fn rows_over_several_lines_read_cell_by_cell() {
        let src = "| Habit | When<br>(local time) | Means |\n|---|---|---|\n| Zoomies | 05:00 | Awake |\n";
        let f = page(src, 60);
        let n = note("Habit | When (local time) | Means", 0);
        let s = locate(&f, &n, &|i| f.lines[i].src);
        let (a, e) = s.quote.expect("found");
        assert_eq!(
            (a.0, e.0),
            (1, 2),
            "from the header's first line to its second"
        );
        assert_eq!(s.parts.len(), 2, "tinted line by line: {s:?}");
        let second = f.lines[2].plain();
        let (from, to) = (s.parts[1].0.1, s.parts[1].1.1);
        assert_eq!(
            second
                .chars()
                .skip(from)
                .take(to + 1 - from)
                .collect::<String>(),
            "local time"
        );
        // A row on one line is found as before, in one stretch.
        let r = locate(&f, &note("Zoomies | 05:00 | Awake", 0), &|i| f.lines[i].src);
        assert_eq!(r.parts.len(), 1);
    }

    #[test]
    fn quotes_keep_their_punctuation() {
        let src = "| Option | Meaning |\n|---|---|\n| -t, --theme NAME | Theme |\n| --font FILE | Font |\n\nEvery key is optional, and so on.\n";
        let mut f = page(src, 60);
        // In front of the dash, not of the letter after it.
        let n = note("-t, --theme NAME", 0);
        let (a, e) = locate(&f, &n, &|i| f.lines[i].src).quote.unwrap();
        let row = f.lines[a.0].plain();
        assert_eq!(row.chars().nth(a.1), Some('-'), "{row:?}");
        assert_eq!(row.chars().nth(e.1), Some('E'));
        let before = f.lines[a.0].plain();
        assert_eq!(tag(&mut f, a, e, "¹", 60), None);
        assert_eq!(
            f.lines[a.0].plain(),
            before.replacen(" -t,", "¹-t,", 1),
            "the number in front"
        );
        // Begun past a dash: the cell's text moves along to make room.
        let mut f = page(src, 60);
        let n = note("t, --theme", 0);
        let (a, e) = locate(&f, &n, &|i| f.lines[i].src).quote.unwrap();
        let before = f.lines[a.0].plain();
        assert_eq!(tag(&mut f, a, e, "³", 60), None);
        let after = f.lines[a.0].plain();
        assert!(after.contains("-³t, --theme NAME"), "{after:?}");
        let rule = |s: &str| s.chars().position(|c| c == '│');
        assert_eq!(rule(&after), rule(&before), "the rule stays put");
        assert_eq!(after.chars().count(), before.chars().count());
        // A column, from its first dash; and a comma at the end.
        let f = page(src, 60);
        let col = note("-t, --theme NAME\n--font FILE", 0);
        let s = locate(&f, &col, &|i| f.lines[i].src);
        let (a, _) = s.quote.unwrap();
        assert_eq!(s.parts.len(), 2, "{s:?}");
        assert_eq!(f.lines[a.0].plain().chars().nth(a.1), Some('-'));
        let n = note("optional,", 0);
        let (_, e) = locate(&f, &n, &|i| f.lines[i].src).quote.unwrap();
        assert_eq!(f.lines[e.0].plain().chars().nth(e.1), Some(','));
    }

    #[test]
    fn table_columns_and_row_ends() {
        let src = "| Spot | Naps |\n|---|--:|\n| Keyboard | 3 |\n| Sunbeam | 7 |\n";
        let n = note("Naps\n3\n7", 0);
        let mut f = page(src, 60);
        let s = locate(&f, &n, &|i| f.lines[i].src);
        assert_eq!(s.parts.len(), 3, "{s:?}");
        let ((l0, _), (l1, _)) = s.quote.unwrap();
        assert!(f.lines[l0].plain().contains("Naps") && f.lines[l1].plain().contains('7'));
        // In the source too, for the lines sent.
        let sf = source_frag(src, 80);
        let ss = locate(&sf, &n, &|_| 0);
        assert_eq!(ss.quote.map(|q| (q.0.0, q.1.0)), Some((0, 3)));
        // Numbers go into the padding in front of a cell.
        let row = note("Sunbeam 7", 0);
        let r = locate(&f, &row, &|i| f.lines[i].src);
        let (a, e) = r.quote.unwrap();
        let before = f.lines[a.0].plain();
        assert_eq!(tag(&mut f, a, e, "¹", 60), None);
        assert_eq!(
            f.lines[a.0].plain(),
            before.replacen(" Sunbeam", "¹Sunbeam", 1)
        );
    }
}
