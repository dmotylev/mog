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
}

/// Where a note sits on a laid-out page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spot {
    /// The line its band goes under.
    pub after: usize,
    /// The quoted text, first and last (line, column), if it was found.
    pub quote: Option<((usize, usize), (usize, usize))>,
}

/// Letters and digits only, lowercased.
fn norm(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Finds `note` on page `f`; `block_of` gives the Markdown block of a line.
pub fn locate(f: &Frag, note: &Note, block_of: &dyn Fn(usize) -> usize) -> Spot {
    // The page's letters and digits, each with the cell it came from.
    let mut hay = String::new();
    let mut at = Vec::new();
    for (i, ln) in f.lines.iter().enumerate() {
        let mut col = 0;
        for c in &ln.cells {
            // Text shown as removed since the last read is not the file's.
            if c.st.removed {
                col += c.w;
                continue;
            }
            for ch in c.s.chars().filter(|c| c.is_alphanumeric()) {
                for low in ch.to_lowercase() {
                    at.push((hay.len(), i, col));
                    hay.push(low);
                }
            }
            col += c.w;
        }
    }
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
    let found = tries.iter().filter(|n| !n.is_empty()).find_map(|n| {
        hay.match_indices(n.as_str())
            .map(|(s, m)| {
                let last = s + m.char_indices().last().map_or(0, |(k, _)| k);
                (cell(s), cell(last))
            })
            .min_by_key(|(a, _)| block_of(a.0).abs_diff(note.block))
    });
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
    }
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

/// A band of `w` columns showing `text`, with a cursor at char `cursor`
/// while it is being edited. `src` is what its lines say they belong to.
/// An empty band being edited shows `hint`.
pub fn band(text: &str, w: usize, cursor: Option<usize>, src: usize, hint: &str) -> Vec<Line> {
    let st = Style {
        band: true,
        ..Style::default()
    };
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
            cs.extend(cells(
                hint,
                &Style {
                    dim: true,
                    ..st.clone()
                },
            ));
        }
        let text_w = w.saturating_sub(2 * MARGIN).max(1);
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
        for row in rows {
            let mut ln = cells(&" ".repeat(MARGIN), &st);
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
        k += n + 1;
    }
    out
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
/// the source lines it is about.
pub fn prompt(file: &str, notes: &[(&Note, Option<(usize, usize)>)]) -> String {
    let mut out = format!("Comments on {file}:\n");
    for (n, lines) in notes {
        out.push('\n');
        for l in n.quote.lines() {
            out.push_str(&format!("> {}\n", l.replace('\t', " | ")));
        }
        match lines {
            Some((a, b)) if a == b => out.push_str(&format!("(line {a})\n")),
            Some((a, b)) => out.push_str(&format!("(lines {a}–{b})\n")),
            None => out.push_str("(no longer in the file)\n"),
        }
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
    fn bands_go_in_and_move_what_follows() {
        let mut f = page(SRC, 80);
        let t0 = f.tables[0].line;
        let b = band("first\nsecond", 30, Some(5), 1, "");
        assert_eq!(b.len(), 2);
        assert!(b[0].cells.iter().any(|c| c.st.cursor), "cursor after first");
        // Typed spaces show, with the cursor after them.
        let typed = band("ab  ", 30, Some(4), 0, "");
        let row: String = typed[0].cells.iter().map(|c| c.s.as_str()).collect();
        assert_eq!(row, format!("{}ab   ", " ".repeat(MARGIN)));
        assert!(typed[0].cells.last().unwrap().st.cursor);
        let typed = band("ab  x", 30, Some(2), 0, "");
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
            "Comments on /p/plan.md:\n\n> Ship it\n> now\n(lines 3–4)\nwhy?\n\n\
             > x | y\n(no longer in the file)\nwhy?\n"
        );
    }
}
