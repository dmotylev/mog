//! What changed in a file since you last read it.
//!
//! The version you last read is kept on disk, one file per document, so it
//! outlives the pane. The page shows the current version against it: new
//! text tinted, removed text struck through where it was. A changed
//! paragraph is compared word by word and wrapped again; a changed table,
//! code block or table shows its old lines struck through above the new. A
//! changed picture or diagram is shown as it is, with a line above saying
//! so, or flipped, as it was.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::layout::{Cell, Frag, Line, Style, Table, wrap};

// ---------------------------------------------------------------- cache

/// Where read versions are kept: ~/.cache/mog/read, or under
/// $XDG_CACHE_HOME. Tests use a directory of their own.
fn cache_dir() -> Option<PathBuf> {
    if cfg!(test) {
        // One per test, which run side by side and clear theirs.
        let t = format!("{:?}", std::thread::current().id());
        let t: String = t.chars().filter(char::is_ascii_digit).collect();
        return Some(
            std::env::temp_dir().join(format!("mog-test-read-{}-{t}", std::process::id())),
        );
    }
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))?;
    Some(base.join("mog").join("read"))
}

/// Keep a read version this long after it was last saved or used.
const KEEP: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// And no more than this much of them in all, dropping the oldest first.
const MAX_BYTES: u64 = 64 << 20;
/// Copies of pictures as read have a limit of their own, so they never
/// push out read versions.
const MAX_PICTURE_BYTES: u64 = 128 << 20;
const HEADER: &str = "mog read 1\n";

/// FNV-1a, so the file name stays the same across builds.
fn hash(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ b as u64).wrapping_mul(0x0100_0000_01b3)
    })
}

fn entry(path: &Path) -> Option<(PathBuf, String)> {
    let key = path.display().to_string();
    Some((cache_dir()?.join(format!("{:016x}", hash(&key))), key))
}

/// The version of `path` last read, if there is one.
pub fn load(path: &Path) -> Option<String> {
    let (file, key) = entry(path)?;
    let data = std::fs::read_to_string(&file).ok()?;
    let rest = data.strip_prefix(HEADER)?;
    let (name, text) = rest.split_once('\n')?;
    if name != key {
        return None;
    }
    // Used now: keep it another 30 days.
    if let Ok(f) = std::fs::File::options().append(true).open(&file) {
        let _ = f.set_modified(SystemTime::now());
    }
    Some(text.to_string())
}

/// Remembers `src` as the version of `path` last read, and its pictures
/// as they are now.
pub fn save(path: &Path, src: &str) {
    let Some((file, key)) = entry(path) else {
        return;
    };
    let Some(dir) = file.parent() else {
        return;
    };
    if private_dir(dir).is_err() {
        return;
    }
    write_private_file(&file, &format!("{HEADER}{key}\n{src}"));
    save_pictures(path, &file, src);
    prune(dir);
}

/// The version to compare `src` with: the one last read, or `src` itself
/// for a file never read before, which is remembered from now on.
pub fn baseline(path: Option<&Path>, src: &str) -> String {
    let Some(path) = path else {
        return src.to_string();
    };
    match load(path) {
        Some(old) => {
            // Read before pictures were remembered: as they are now.
            if let Some((file, _)) = entry(path)
                && !pictures_file(&file).exists()
            {
                save_pictures(path, &file, &old);
            }
            old
        }
        None => {
            save(path, src);
            src.to_string()
        }
    }
}

// ---------------------------------------------------------------- pictures
//
// A picture can change while the Markdown showing it does not. When a file
// is read, each local picture's fingerprint is kept with it, and a copy of
// the picture, so a changed one is shown as changed, and can be flipped to
// how it was.

/// Pictures larger than this are not kept, and their changes go unseen.
const MAX_PICTURE: u64 = 8 << 20;

/// Where the fingerprints of the pictures of read version `file` are.
fn pictures_file(file: &Path) -> PathBuf {
    let mut name = file.as_os_str().to_owned();
    name.push("-pictures");
    PathBuf::from(name)
}

/// The files of the local pictures `src` shows, from the file at `path`.
pub fn picture_files(path: &Path, src: &str) -> Vec<PathBuf> {
    pictures(path, src).into_iter().map(|p| p.1).collect()
}

/// The local pictures `src` shows, from the file at `path`: each
/// destination as written, and its file.
fn pictures(path: &Path, src: &str) -> Vec<(String, PathBuf)> {
    let dir = path.parent().unwrap_or(Path::new("."));
    let arena = comrak::Arena::new();
    let root = comrak::parse_document(&arena, src, &crate::layout::options());
    let mut out: Vec<(String, PathBuf)> = Vec::new();
    for n in root.descendants() {
        if let comrak::nodes::NodeValue::Image(l) = &n.data.borrow().value
            && !out.iter().any(|(d, _)| *d == l.url)
            && let Some(p) = crate::images::local_image(&l.url, dir)
        {
            out.push((l.url.clone(), p));
        }
    }
    out
}

thread_local! {
    /// Fingerprints by file, with the time and size they were taken at.
    static PRINTS: std::cell::RefCell<std::collections::HashMap<PathBuf, (SystemTime, u64, u64)>> =
        Default::default();
}

/// What a picture's bytes hash to, if it is there and not too large.
fn fingerprint(file: &Path) -> Option<u64> {
    let m = std::fs::metadata(file).ok()?;
    if !m.is_file() || m.len() > MAX_PICTURE {
        return None;
    }
    let when = m.modified().ok()?;
    if let Some(fp) = PRINTS.with_borrow(|p| {
        p.get(file)
            .filter(|&&(w, n, _)| w == when && n == m.len())
            .map(|e| e.2)
    }) {
        return Some(fp);
    }
    let data = std::fs::read(file).ok()?;
    let fp = data.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &b| {
        (h ^ b as u64).wrapping_mul(0x0100_0000_01b3)
    });
    PRINTS.with_borrow_mut(|p| p.insert(file.to_path_buf(), (when, m.len(), fp)));
    Some(fp)
}

/// The kept copy of a picture with fingerprint `fp`, next to read versions.
fn copy_of(dir: &Path, fp: u64, pic: &Path) -> PathBuf {
    let ext = pic
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    dir.join(format!("p{fp:016x}{ext}"))
}

/// Keeps the fingerprints of the pictures `src` shows, and copies of them.
fn save_pictures(path: &Path, file: &Path, src: &str) {
    let Some(dir) = file.parent() else {
        return;
    };
    let mut list = String::new();
    for (dest, pic) in pictures(path, src) {
        let Some(fp) = fingerprint(&pic) else {
            continue;
        };
        let copy = copy_of(dir, fp, &pic);
        if copy.exists() {
            touch(&copy);
        } else {
            let Ok(data) = std::fs::read(&pic) else {
                continue;
            };
            let tmp = copy.with_extension("tmp");
            if write_private_bytes(&tmp, &data).is_err() || std::fs::rename(&tmp, &copy).is_err() {
                let _ = std::fs::remove_file(&tmp);
                continue;
            }
        }
        list.push_str(&format!("{fp:016x}\t{dest}\n"));
    }
    write_private_file(&pictures_file(file), &list);
}

/// Marks `file` as used, so it is kept longer: at most once a day, as a
/// picture's time is part of what it is cached by, and a new time would
/// load it again.
fn touch(file: &Path) {
    let day = Duration::from_secs(24 * 60 * 60);
    let fresh = std::fs::metadata(file)
        .and_then(|m| m.modified())
        .is_ok_and(|t| t.elapsed().unwrap_or_default() < day);
    if !fresh && let Ok(f) = std::fs::File::options().append(true).open(file) {
        let _ = f.set_modified(SystemTime::now());
    }
}

/// `old`, the version of `path` last read, with each picture changed since
/// shown from its copy, as it was. So the block showing it differs, and is
/// shown as changed.
pub fn as_read(path: &Path, old: &str) -> String {
    let Some((file, _)) = entry(path) else {
        return old.to_string();
    };
    let Ok(list) = std::fs::read_to_string(pictures_file(&file)) else {
        return old.to_string();
    };
    touch(&pictures_file(&file));
    let dir = file.parent().unwrap_or(Path::new("."));
    let here = path.parent().unwrap_or(Path::new("."));
    let mut out = old.to_string();
    for (fp, dest) in list.lines().filter_map(|l| l.split_once('\t')) {
        let Ok(fp) = u64::from_str_radix(fp, 16) else {
            continue;
        };
        let Some(pic) = crate::images::local_image(dest, here) else {
            continue;
        };
        if fingerprint(&pic) == Some(fp) {
            continue;
        }
        let copy = copy_of(dir, fp, &pic);
        if !copy.exists() {
            continue;
        }
        touch(&copy);
        out = out.replace(&format!("]({dest}"), &format!("](<{}>", copy.display()));
    }
    out
}

/// Writes `data` to `file`, readable only by you, replacing it whole.
pub fn write_private_file(file: &Path, data: &str) {
    let tmp = file.with_extension("tmp");
    if write_private(&tmp, data).is_err() || std::fs::rename(&tmp, file).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

#[cfg(unix)]
pub fn private_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
}

#[cfg(not(unix))]
pub fn private_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)
}

fn write_private(file: &Path, data: &str) -> std::io::Result<()> {
    write_private_bytes(file, data.as_bytes())
}

fn write_private_bytes(file: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut o = std::fs::File::options();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    o.open(file)?.write_all(data)
}

/// Drops versions unused for 30 days, then the oldest past the size limit.
fn prune(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let now = SystemTime::now();
    let mut kept: Vec<(SystemTime, u64, PathBuf)> = Vec::new();
    for e in rd.flatten() {
        let Ok(m) = e.metadata() else { continue };
        let when = m.modified().unwrap_or(now);
        if now.duration_since(when).unwrap_or_default() > KEEP {
            let _ = std::fs::remove_file(e.path());
        } else {
            kept.push((when, m.len(), e.path()));
        }
    }
    kept.sort();
    let (pictures, versions): (Vec<_>, Vec<_>) = kept.into_iter().partition(|k| {
        k.2.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with('p'))
    });
    for (kept, max) in [(versions, MAX_BYTES), (pictures, MAX_PICTURE_BYTES)] {
        let mut total: u64 = kept.iter().map(|k| k.1).sum();
        for (_, len, p) in kept {
            if total <= max {
                break;
            }
            let _ = std::fs::remove_file(p);
            total -= len;
        }
    }
}

// ---------------------------------------------------------------- diff

#[derive(Clone, Copy, Debug, PartialEq)]
enum Op {
    Same(usize, usize),
    Del(usize),
    Ins(usize),
}

/// The longest common subsequence of `a` and `b`, as edits. Very long
/// middles that differ are taken as replaced whole.
fn diff<T: PartialEq>(a: &[T], b: &[T]) -> Vec<Op> {
    let pre = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let suf = a[pre..]
        .iter()
        .rev()
        .zip(b[pre..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let (am, bm) = (&a[pre..a.len() - suf], &b[pre..b.len() - suf]);
    let mut out: Vec<Op> = (0..pre).map(|k| Op::Same(k, k)).collect();
    let (n, m) = (am.len(), bm.len());
    if n * m > 4_000_000 {
        out.extend((0..n).map(|i| Op::Del(pre + i)));
        out.extend((0..m).map(|j| Op::Ins(pre + j)));
    } else {
        // lcs[i][j]: the common length of am[i..] and bm[j..].
        let mut lcs = vec![0u32; (n + 1) * (m + 1)];
        let at = |i: usize, j: usize| i * (m + 1) + j;
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                lcs[at(i, j)] = if am[i] == bm[j] {
                    lcs[at(i + 1, j + 1)] + 1
                } else {
                    lcs[at(i + 1, j)].max(lcs[at(i, j + 1)])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < n || j < m {
            if i < n && j < m && am[i] == bm[j] {
                out.push(Op::Same(pre + i, pre + j));
                i += 1;
                j += 1;
            } else if i < n && (j == m || lcs[at(i + 1, j)] >= lcs[at(i, j + 1)]) {
                // Removed before added, as it reads.
                out.push(Op::Del(pre + i));
                i += 1;
            } else {
                out.push(Op::Ins(pre + j));
                j += 1;
            }
        }
    }
    let (la, lb) = (a.len() - suf, b.len() - suf);
    out.extend((0..suf).map(|k| Op::Same(la + k, lb + k)));
    out
}

/// Runs of edits between unchanged items: (deleted, inserted).
fn hunks(ops: &[Op]) -> Vec<(Vec<usize>, Vec<usize>)> {
    let mut out = Vec::new();
    let (mut del, mut ins) = (Vec::new(), Vec::new());
    for op in ops {
        match *op {
            Op::Del(i) => del.push(i),
            Op::Ins(j) => ins.push(j),
            Op::Same(..) => {
                if !del.is_empty() || !ins.is_empty() {
                    out.push((std::mem::take(&mut del), std::mem::take(&mut ins)));
                }
            }
        }
    }
    if !del.is_empty() || !ins.is_empty() {
        out.push((del, ins));
    }
    out
}

// ---------------------------------------------------------------- marking

/// The source of each top-level block of `src`, to compare by.
pub fn blocks(src: &str) -> Vec<String> {
    let lines: Vec<&str> = src.split('\n').collect();
    let starts = crate::layout::block_starts(src);
    (0..starts.len())
        .map(|k| {
            let end = starts.get(k + 1).copied().unwrap_or(lines.len());
            lines[starts[k].min(lines.len())..end.min(lines.len())]
                .join("\n")
                .trim()
                .to_string()
        })
        .collect()
}

/// The source's lines, to compare the source view by.
pub fn source_lines(src: &str) -> Vec<String> {
    src.trim_end_matches('\n')
        .split('\n')
        .map(|l| l.trim_end().to_string())
        .collect()
}

/// The lines of each unit (block or source line), by their `src`.
fn ranges(f: &Frag, n: usize) -> Vec<Option<Range<usize>>> {
    let mut out: Vec<Option<Range<usize>>> = vec![None; n];
    for (i, ln) in f.lines.iter().enumerate() {
        if let Some(r) = out.get_mut(ln.src) {
            match r {
                Some(r) => r.end = i + 1,
                None => *r = Some(i..i + 1),
            }
        }
    }
    out
}

/// Marks the text in `cells[from..to]`: not the layout's own cells, such
/// as rules, padding, indents and bullets, but only what the file says.
/// A space is text between two words.
fn mark_text(cells: &mut [Cell], from: usize, to: usize, f: fn(&mut Style)) {
    let to = to.min(cells.len());
    let text = |c: &Cell| c.s != " " && !c.st.line;
    let from = from.max(prefix(cells)).min(to);
    let marks: Vec<bool> = (from..to)
        .map(|k| {
            text(&cells[k])
                || (k > from
                    && k + 1 < to
                    && text(&cells[k - 1])
                    && text(&cells[k + 1])
                    && !cells[k - 1].st.line
                    && !cells[k + 1].st.line)
        })
        .collect();
    for (k, m) in (from..to).zip(marks) {
        if m {
            f(&mut cells[k].st);
        }
    }
}

fn mark_line(l: &Line, f: fn(&mut Style)) -> Line {
    let mut l = l.clone();
    let n = l.cells.len();
    mark_text(&mut l.cells, 0, n, f);
    l
}

/// Old lines, struck through, belonging to unit `src` of the new page.
fn struck(lines: &[Line], src: usize) -> Vec<Line> {
    let mut out: Vec<Line> = lines
        .iter()
        .map(|l| {
            let mut l = mark_line(l, |st| st.removed = true);
            for c in &mut l.cells {
                c.st.hidden = false;
            }
            l
        })
        .collect();
    // Blank lines around it would only add space.
    while out.last().is_some_and(|l| l.plain().trim().is_empty()) {
        out.pop();
    }
    let lead = out
        .iter()
        .take_while(|l| l.plain().trim().is_empty())
        .count();
    out.drain(..lead);
    for l in &mut out {
        l.src = src;
        l.extra.clear();
    }
    out
}

/// New lines, their text tinted.
fn added(lines: &[Line]) -> Vec<Line> {
    lines
        .iter()
        .map(|l| mark_line(l, |st| st.added = true))
        .collect()
}

/// How many cells at the start of a line are its indent and markers,
/// such as "• ", "  ", "│ " or "12. ".
fn prefix(cs: &[Cell]) -> usize {
    let mut k = 0;
    loop {
        while cs.get(k).is_some_and(|c| c.s == " ") {
            k += 1;
        }
        let tok = cs[k..].iter().take_while(|c| c.s != " ").count();
        let t: String = cs[k..k + tok].iter().map(|c| c.s.as_str()).collect();
        let marker = !t.is_empty()
            && tok <= 4
            && cs.get(k + tok).is_some()
            && (t.chars().all(|c| !c.is_alphanumeric())
                || (t.len() > 1
                    && t[..t.len() - 1].chars().all(|c| c.is_ascii_digit())
                    && (t.ends_with('.') || t.ends_with(')'))));
        if !marker {
            return k;
        }
        k += tok;
    }
}

/// Whether a run of lines is wrapped text that can be wrapped again: no
/// code, and no list item or other block starting inside it.
fn rewrappable(lines: &[Line]) -> bool {
    lines.iter().enumerate().all(|(n, l)| {
        let p = prefix(&l.cells);
        !l.fill
            && !l.cells.iter().any(|c| c.st.hidden)
            && (n == 0 || l.cells[..p].iter().all(|c| c.s == " " || c.s == "│"))
    })
}

/// Words of a run of lines, after each line's prefix.
fn words(lines: &[Line]) -> Vec<Vec<Cell>> {
    let mut out = Vec::new();
    for l in lines {
        let cs = &l.cells[prefix(&l.cells)..];
        for w in cs.split(|c| c.s == " ") {
            if !w.is_empty() {
                out.push(w.to_vec());
            }
        }
    }
    out
}

/// One paragraph from its old and new lines: removed words struck
/// through, new ones tinted, wrapped again to `w`.
fn merge(old: &[Line], new: &[Line], w: usize) -> Vec<Line> {
    let first: Vec<Cell> = new[0].cells[..prefix(&new[0].cells)].to_vec();
    let cont: Vec<Cell> = match new.get(1).or(old.get(1)) {
        Some(l) => l.cells[..prefix(&l.cells)].to_vec(),
        None => first
            .iter()
            .map(|c| Cell {
                s: " ".repeat(c.w),
                w: c.w,
                st: Style::default(),
            })
            .collect(),
    };
    let (a, b) = (words(old), words(new));
    let key = |w: &Vec<Cell>| w.iter().map(|c| c.s.as_str()).collect::<String>();
    let (ka, kb): (Vec<String>, Vec<String>) =
        (a.iter().map(key).collect(), b.iter().map(key).collect());
    let mut flat: Vec<Cell> = Vec::new();
    let mut last: Option<Style> = None;
    for op in diff(&ka, &kb) {
        let (mut word, mark): (Vec<Cell>, fn(&mut Style)) = match op {
            Op::Same(_, j) => (b[j].clone(), |_| {}),
            Op::Del(i) => (a[i].clone(), |st| st.removed = true),
            Op::Ins(j) => (b[j].clone(), |st| st.added = true),
        };
        for c in &mut word {
            mark(&mut c.st);
        }
        if let Some(prev) = &last {
            // A space between two marked words is marked too.
            let mut st = Style::default();
            let here = &word[0].st;
            st.removed = prev.removed && here.removed;
            st.added = prev.added && here.added;
            flat.push(Cell {
                s: " ".into(),
                w: 1,
                st,
            });
        }
        last = Some(word[0].st.clone());
        flat.extend(word);
    }
    let pw = crate::layout::width(&first).max(crate::layout::width(&cont));
    wrap(&flat, w.saturating_sub(pw).max(8))
        .into_iter()
        .enumerate()
        .map(|(n, row)| {
            let mut cells = if n == 0 { first.clone() } else { cont.clone() };
            cells.extend(row);
            Line {
                cells,
                src: new[0].src,
                ..Line::default()
            }
        })
        .collect()
}

/// A table row's cells, as Markdown.
fn row_cells(row: &str) -> Vec<String> {
    let row = row.trim();
    let row = row.strip_prefix('|').unwrap_or(row);
    let row = row
        .strip_suffix('|')
        .filter(|r| !r.ends_with('\\'))
        .unwrap_or(row);
    let mut out = vec![String::new()];
    let mut esc = false;
    for c in row.chars() {
        if c == '|' && !esc {
            out.push(String::new());
        } else {
            out.last_mut().expect("one cell at least").push(c);
        }
        esc = c == '\\' && !esc;
    }
    out.into_iter().map(|c| c.trim().to_string()).collect()
}

/// Whether a word of a merged cell was removed, added or kept.
#[derive(Clone, Copy, PartialEq)]
enum Word {
    Kept,
    Removed,
    Added,
}

/// One row from an old and a new one with as many cells: each changed
/// cell holds its removed and added words, in order, as the paragraphs
/// do. Gives the row, and each cell's words if it changed.
fn merge_row(old: &str, new: &str, cols: usize) -> Option<(String, Vec<Option<Vec<Word>>>)> {
    // Cells past the header's are not shown; missing ones are empty.
    let fit = |mut c: Vec<String>| {
        c.resize(cols, String::new());
        c
    };
    let (a, b) = (fit(row_cells(old)), fit(row_cells(new)));
    if cols == 0 {
        return None;
    }
    let mut cells = Vec::new();
    let mut words = Vec::new();
    for (x, y) in a.iter().zip(&b) {
        if x == y {
            cells.push(y.clone());
            words.push(None);
            continue;
        }
        let (wa, wb): (Vec<&str>, Vec<&str>) = (
            x.split_whitespace().collect(),
            y.split_whitespace().collect(),
        );
        let mut text = Vec::new();
        let mut kinds = Vec::new();
        for op in diff(&wa, &wb) {
            let (t, k) = match op {
                Op::Same(_, j) => (wb[j], Word::Kept),
                Op::Del(i) => (wa[i], Word::Removed),
                Op::Ins(j) => (wb[j], Word::Added),
            };
            text.push(t);
            kinds.push(k);
        }
        cells.push(text.join(" "));
        words.push(Some(kinds));
    }
    Some((format!("| {} |", cells.join(" | ")), words))
}

/// Marks the words of a merged cell, laid out in `lines` between columns
/// `x0` and `x1`. False if the layout's words do not match them.
fn mark_words(lines: &mut [Line], x0: usize, x1: usize, kinds: &[Word]) -> bool {
    let mut spans = Vec::new(); // (line, first cell, end)
    for (n, l) in lines.iter().enumerate() {
        let mut x = 0;
        let mut start = None;
        for (k, c) in l.cells.iter().enumerate() {
            let inside = x >= x0 && x < x1 && c.s != " " && !c.st.line;
            match (inside, start) {
                (true, None) => start = Some(k),
                (false, Some(s)) => {
                    spans.push((n, s, k));
                    start = None;
                }
                _ => {}
            }
            x += c.w;
        }
        if let Some(s) = start {
            spans.push((n, s, l.cells.len()));
        }
    }
    if spans.len() != kinds.len() {
        return false;
    }
    for (k, &(n, s, e)) in spans.iter().enumerate() {
        let mark: fn(&mut Style) = match kinds[k] {
            Word::Kept => continue,
            Word::Removed => |st| st.removed = true,
            Word::Added => |st| st.added = true,
        };
        // The space before it too, when the word before is marked the same.
        let from = match spans.get(k.wrapping_sub(1)) {
            Some(&(pn, _, pe)) if pn == n && pe + 1 == s && kinds[k - 1] == kinds[k] => pe,
            _ => s,
        };
        for c in &mut lines[n].cells[from..e] {
            mark(&mut c.st);
        }
    }
    true
}

/// A changed table with only what changed marked. A changed row is one
/// row whose changed cells show their removed and added words, as the
/// paragraphs do; added rows are green, removed ones red, in place. None
/// if the header changed.
fn table_rows(old: &str, new: &str, lay: &dyn Fn(&str) -> Frag) -> Option<(Vec<Line>, Table)> {
    let ol: Vec<&str> = old.lines().map(str::trim).collect();
    let nl: Vec<&str> = new.lines().map(str::trim).collect();
    if ol.len() < 2 || nl.len() < 2 || ol[0] != nl[0] {
        return None;
    }
    // The rows of the merged table: (source, is old, row it pairs with).
    #[derive(Clone, Copy, PartialEq)]
    enum Kind {
        Same,
        Old(Option<usize>),
        New(Option<usize>),
        /// Merged, with its words at this index of `merged`.
        Both(usize),
    }
    let mut merged: Vec<(String, Vec<Option<Vec<Word>>>)> = Vec::new();
    let mut rows: Vec<(&str, Kind)> = Vec::new();
    let ops = diff(&ol[2..], &nl[2..]);
    let mut k = 0;
    while k < ops.len() {
        if let Op::Same(_, j) = ops[k] {
            rows.push((nl[2 + j], Kind::Same));
            k += 1;
            continue;
        }
        let (mut del, mut ins) = (Vec::new(), Vec::new());
        while let Some(op) = ops.get(k) {
            match *op {
                Op::Del(i) => del.push(i),
                Op::Ins(j) => ins.push(j),
                Op::Same(..) => break,
            }
            k += 1;
        }
        let paired = del.len().min(ins.len());
        for p in 0..paired {
            let (o, n) = (ol[2 + del[p]], nl[2 + ins[p]]);
            if let Some(m) = merge_row(o, n, row_cells(nl[0]).len()) {
                rows.push(("", Kind::Both(merged.len())));
                merged.push(m);
                continue;
            }
            let at = rows.len();
            rows.push((o, Kind::Old(Some(at + 1))));
            rows.push((n, Kind::New(Some(at))));
        }
        rows.extend(del[paired..].iter().map(|&i| (ol[2 + i], Kind::Old(None))));
        rows.extend(ins[paired..].iter().map(|&j| (nl[2 + j], Kind::New(None))));
    }
    let src: Vec<&str> = [nl[0], nl[1]]
        .into_iter()
        .chain(rows.iter().map(|r| match r.1 {
            Kind::Both(m) => merged[m].0.as_str(),
            _ => r.0,
        }))
        .collect();
    let f = lay(&src.join("\n"));
    let mut t = f.tables.first()?.clone();
    if t.rows.len() != rows.len() + 1 || t.text.len() != t.rows.len() {
        return None;
    }
    let mut lines: Vec<Line> = f.lines[t.line..t.line + t.lines].to_vec();
    for (r, (_, kind)) in rows.iter().enumerate() {
        if let Kind::Both(m) = *kind {
            let (start, n) = t.rows[r + 1];
            // Copied, a cell is its new text.
            for (c, words) in merged[m].1.iter().enumerate() {
                if let (Some(words), Some(cell)) = (words, t.text[r + 1].get_mut(c)) {
                    let kept: Vec<&str> = cell
                        .split_whitespace()
                        .zip(words)
                        .filter(|(_, w)| **w != Word::Removed)
                        .map(|(s, _)| s)
                        .collect();
                    *cell = kept.join(" ");
                }
            }
            for (c, words) in merged[m].1.iter().enumerate() {
                let (Some(words), Some(&(x0, x1))) = (words, t.cols.get(c)) else {
                    continue;
                };
                let rows = &mut lines[start..start + n];
                if !mark_words(rows, x0, x1, words) {
                    // Formatting changed the words: mark the cell as new.
                    for l in rows {
                        mark_text(&mut l.cells, x0, x1, |st| st.added = true);
                    }
                }
            }
            continue;
        }
        let (mark, pair): (fn(&mut Style), Option<usize>) = match *kind {
            Kind::Same | Kind::Both(_) => continue,
            Kind::Old(p) => (|st| st.removed = true, p),
            Kind::New(p) => (|st| st.added = true, p),
        };
        let (start, n) = t.rows[r + 1];
        for (c, &(x0, x1)) in t.cols.iter().enumerate() {
            let same = pair.is_some_and(|p| t.text[p + 1].get(c) == t.text[r + 1].get(c));
            if same {
                continue;
            }
            for l in &mut lines[start..start + n] {
                mark_text(&mut l.cells, x0, x1, mark);
            }
        }
    }
    // A removed row is not copied.
    for (r, (_, kind)) in rows.iter().enumerate() {
        if let Kind::Old(_) = kind {
            t.text[r + 1].clear();
        }
    }
    t.line = 0;
    Some((lines, t))
}

/// How changed pictures and diagrams are shown: as they are, under a line
/// saying they changed, or with `before`, as they were.
pub struct Pics<'a> {
    pub before: bool,
    /// The key that flips them, for that line.
    pub key: String,
    /// Lays out a block with its pictures drawn.
    pub lay: &'a mut dyn FnMut(&str) -> Frag,
}

/// The line above a changed picture: centred in `w` if the picture is,
/// else at its left edge, `col`.
fn flip_line(col: usize, centred: bool, w: usize, src: usize, pics: &Pics) -> Line {
    let (text, st) = if pics.before {
        (
            format!(
                "as it was when you last read it · {} shows it now",
                pics.key
            ),
            // Red as removed text, not struck through: nothing is gone.
            Style {
                was: true,
                ..Style::default()
            },
        )
    } else {
        (
            format!(
                "changed since you last read it · {} shows it before",
                pics.key
            ),
            Style {
                added: true,
                ..Style::default()
            },
        )
    };
    let text = crate::layout::cells(&text, &st);
    let col = if centred {
        w.saturating_sub(crate::layout::width(&text)) / 2
    } else {
        col
    };
    let mut cells = crate::layout::cells(&" ".repeat(col), &Style::default());
    cells.extend(text);
    Line {
        cells,
        src,
        flip: true,
        ..Line::default()
    }
}

/// Marks on `new` what changed since `old`, the same text laid out the
/// same way. `units` are what the lines' `src` number, in each. Gives the
/// first line of each change: of each changed unit if `each`, else of each
/// run of changed units.
#[allow(clippy::too_many_arguments)]
pub fn mark(
    new: &mut Frag,
    new_units: &[String],
    old: &Frag,
    old_units: &[String],
    w: usize,
    each: bool,
    lay: &dyn Fn(&str) -> Frag,
    mut pics: Option<Pics>,
) -> Vec<usize> {
    let ops = diff(old_units, new_units);
    let (nr, or) = (ranges(new, new_units.len()), ranges(old, old_units.len()));
    let old_lines = |i: usize| -> &[Line] {
        or.get(i)
            .cloned()
            .flatten()
            .map_or(&[][..], |r| &old.lines[r])
    };
    // What happens at each new unit: struck old lines go before it, and
    // its own lines are kept, tinted, or merged with an old unit.
    enum How {
        Added,
        Changed(usize),
    }
    let mut how: Vec<Option<(How, usize)>> = (0..new_units.len()).map(|_| None).collect();
    let mut before: Vec<Vec<(usize, usize)>> = vec![Vec::new(); new_units.len() + 1];
    let next_same = |k: usize| {
        ops[k..]
            .iter()
            .find_map(|o| match o {
                Op::Same(_, j) => Some(*j),
                _ => None,
            })
            .unwrap_or(new_units.len())
    };
    let mut k = 0;
    // Each changed unit is a change of its own; added units next to each
    // other are one, as are removed ones.
    let mut id = 0;
    for (del, ins) in hunks(&ops) {
        while !matches!(ops.get(k), Some(Op::Del(_) | Op::Ins(_))) {
            k += 1;
        }
        k += del.len() + ins.len();
        let paired = del.len().min(ins.len());
        if !each {
            id += 1;
        }
        for p in 0..paired {
            id += each as usize;
            how[ins[p]] = Some((How::Changed(del[p]), id));
        }
        id += each as usize;
        for &j in &ins[paired..] {
            how[j] = Some((How::Added, id));
        }
        let at = ins.last().map_or_else(|| next_same(k), |j| j + 1);
        // Deleted units go after the changed ones of their hunk.
        id += each as usize;
        for &i in &del[paired..] {
            before[at.min(new_units.len())].push((i, id));
        }
    }

    let src = std::mem::take(&mut new.lines);
    let unit_of_start: std::collections::HashMap<usize, usize> = nr
        .iter()
        .enumerate()
        .filter_map(|(j, r)| r.as_ref().map(|r| (r.start, j)))
        .collect();
    let in_picture = |r: &Range<usize>| {
        new.images
            .iter()
            .any(|p| p.line < r.end && r.start < p.line + p.rows)
    };
    let in_table = |r: &Range<usize>| {
        new.tables
            .iter()
            .any(|t| t.line < r.end && r.start < t.line + t.lines)
    };
    let mut out: Vec<Line> = Vec::with_capacity(src.len());
    let mut swapped: Vec<(usize, Table)> = Vec::new();
    // Pictures flipped: the new ones' lines, and the old ones in their place.
    let mut gone: Vec<Range<usize>> = Vec::new();
    let mut was: Vec<crate::layout::Placed> = Vec::new();
    let mut shift = vec![0; src.len()];
    let mut starts: Vec<(usize, usize)> = Vec::new(); // (hunk, line)
    let note = |h: usize, at: usize, starts: &mut Vec<(usize, usize)>| {
        if !starts.iter().any(|s| s.0 == h) {
            starts.push((h, at));
        }
    };
    let emit_before = |j: usize, out: &mut Vec<Line>, starts: &mut Vec<(usize, usize)>| {
        let owner = out
            .last()
            .map_or(j.min(new_units.len().saturating_sub(1)), |l| l.src);
        for &(i, h) in &before[j] {
            let s = struck(old_lines(i), owner);
            if !s.is_empty() {
                note(h, out.len(), starts);
                out.extend(s);
                out.push(Line {
                    src: owner,
                    ..Line::default()
                });
            }
        }
    };
    let mut i = 0;
    while i < src.len() {
        let Some(&j) = unit_of_start.get(&i) else {
            shift[i] = out.len();
            out.push(src[i].clone());
            i += 1;
            continue;
        };
        emit_before(j, &mut out, &mut starts);
        let r = nr[j].clone().expect("a unit that starts here");
        let lines = &src[r.clone()];
        match &how[j] {
            None => {
                for (n, l) in lines.iter().enumerate() {
                    shift[r.start + n] = out.len();
                    out.push(l.clone());
                }
            }
            Some((How::Added, h)) => {
                note(*h, out.len(), &mut starts);
                for (n, l) in added(lines).into_iter().enumerate() {
                    shift[r.start + n] = out.len();
                    out.push(l);
                }
            }
            Some((How::Changed(oi), h)) => {
                note(*h, out.len(), &mut starts);
                let old = old_lines(*oi);
                let table = new
                    .tables
                    .iter()
                    .position(|t| r.start <= t.line && t.line + t.lines <= r.end)
                    .filter(|_| !in_picture(&r))
                    .and_then(|ti| {
                        table_rows(&old_units[*oi], &new_units[j], lay).map(|m| (ti, m))
                    });
                if let Some((ti, (rows, mut t))) = table {
                    // Only the rows that changed, in the table itself.
                    let tl = new.tables[ti].line;
                    let end = tl + new.tables[ti].lines;
                    for n in r.start..tl {
                        shift[n] = out.len();
                        out.push(src[n].clone());
                    }
                    t.line = out.len();
                    shift[tl..end].fill(out.len());
                    out.extend(rows.into_iter().map(|mut l| {
                        l.src = j;
                        l
                    }));
                    for n in end..r.end {
                        shift[n] = out.len();
                        out.push(src[n].clone());
                    }
                    swapped.push((ti, t));
                } else if let Some(pics) = pics.as_mut().filter(|_| in_picture(&r)) {
                    let here: Vec<_> = new.images.iter().filter(|p| r.contains(&p.line)).collect();
                    let col = here.iter().map(|p| p.col).min().unwrap_or(0);
                    // Centred as the picture is: the same space on each side.
                    let centred = here.iter().any(|p| {
                        p.col > 0 && (w.saturating_sub(p.col + p.cols)).abs_diff(p.col) <= 1
                    });
                    out.push(flip_line(col, centred, w, j, pics));
                    if pics.before {
                        let mut o = (pics.lay)(&old_units[*oi]);
                        // Laid out alone, it lacks the space after it on
                        // the page: as much as after the new one.
                        let below = |len: usize, ims: &[&crate::layout::Placed]| {
                            len - ims
                                .iter()
                                .map(|p| p.line + p.rows)
                                .max()
                                .unwrap_or(len)
                                .min(len)
                        };
                        let want = below(r.end, &here);
                        let had = below(o.lines.len(), &o.images.iter().collect::<Vec<_>>());
                        o.lines.extend((had..want).map(|_| Line::default()));
                        let at = out.len();
                        shift[r.clone()].fill(at);
                        gone.push(r.clone());
                        was.extend(o.images.drain(..).map(|mut p| {
                            p.line += at;
                            p
                        }));
                        out.extend(o.lines.into_iter().map(|mut l| {
                            l.src = j;
                            l
                        }));
                    } else {
                        for (n, l) in lines.iter().enumerate() {
                            shift[r.start + n] = out.len();
                            out.push(l.clone());
                        }
                    }
                } else if in_picture(&r) || in_table(&r) {
                    // Kept whole: the old version struck through above.
                    let s = struck(old, j);
                    if !s.is_empty() {
                        out.extend(s);
                        out.push(Line {
                            src: j,
                            ..Line::default()
                        });
                    }
                    let old_rows: Vec<String> = old.iter().map(|l| l.plain()).collect();
                    for (n, l) in lines.iter().enumerate() {
                        shift[r.start + n] = out.len();
                        let fresh = !l.plain().trim().is_empty() && !old_rows.contains(&l.plain());
                        out.push(if fresh && !in_picture(&(r.start + n..r.start + n + 1)) {
                            added(std::slice::from_ref(l)).remove(0)
                        } else {
                            l.clone()
                        });
                    }
                } else {
                    let ka: Vec<String> = old
                        .iter()
                        .map(|l| l.plain().trim_end().to_string())
                        .collect();
                    let kb: Vec<String> = lines
                        .iter()
                        .map(|l| l.plain().trim_end().to_string())
                        .collect();
                    let line_ops = diff(&ka, &kb);
                    let mut m = 0;
                    for (del, ins) in hunks(&line_ops).into_iter().chain([(vec![], vec![])]) {
                        // Unchanged lines up to this run.
                        let upto = ins.first().copied().unwrap_or_else(|| {
                            // A run of deletions only: up to the next new line.
                            line_ops
                                .iter()
                                .skip_while(|o| !matches!(o, Op::Del(d) if Some(d) == del.first()))
                                .find_map(|o| match o {
                                    Op::Same(_, b) => Some(*b),
                                    _ => None,
                                })
                                .unwrap_or(lines.len())
                        });
                        while m < upto.min(lines.len()) {
                            shift[r.start + m] = out.len();
                            out.push(lines[m].clone());
                            m += 1;
                        }
                        if del.is_empty() && ins.is_empty() {
                            break;
                        }
                        let a: Vec<Line> = del.iter().map(|&d| old[d].clone()).collect();
                        let b: Vec<Line> = ins.iter().map(|&n| lines[n].clone()).collect();
                        let at = out.len();
                        if !a.is_empty() && !b.is_empty() && rewrappable(&a) && rewrappable(&b) {
                            out.extend(merge(&a, &b, w));
                        } else {
                            out.extend(a.iter().map(|l| {
                                let mut l = mark_line(l, |st| st.removed = true);
                                l.src = j;
                                l
                            }));
                            out.extend(added(&b));
                        }
                        for &n in &ins {
                            shift[r.start + n] = at;
                        }
                        m += ins.len();
                    }
                }
            }
        }
        i = r.end;
    }
    emit_before(new_units.len(), &mut out, &mut starts);
    let moved = |l: usize| shift.get(l).copied().unwrap_or(out.len());
    new.images
        .retain(|p| !gone.iter().any(|r| r.contains(&p.line)));
    for p in &mut new.images {
        p.line = moved(p.line);
    }
    new.images.extend(was);
    new.images.sort_by_key(|p| p.line);
    for t in &mut new.tables {
        t.line = moved(t.line);
    }
    for (ti, t) in swapped {
        new.tables[ti] = t;
    }
    new.lines = out;
    let mut at: Vec<usize> = starts.into_iter().map(|s| s.1).collect();
    at.sort_unstable();
    at.dedup();
    at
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

    /// The page of `new` marked against `old`, as text with removed words
    /// in [-…-] and added ones in {+…+}.
    fn shown(old: &str, new: &str, w: usize) -> (String, Vec<usize>) {
        let mut f = page(new, w);
        let at = mark(
            &mut f,
            &blocks(new),
            &page(old, w),
            &blocks(old),
            w,
            true,
            &|s| page(s, w),
            None,
        );
        let mut s = String::new();
        for l in &f.lines {
            let mut state = (false, false);
            for c in &l.cells {
                let now = (c.st.removed, c.st.added);
                if now != state {
                    if state.0 {
                        s.push_str("-]");
                    }
                    if state.1 {
                        s.push_str("+}");
                    }
                    if now.0 {
                        s.push_str("[-");
                    }
                    if now.1 {
                        s.push_str("{+");
                    }
                    state = now;
                }
                s.push_str(&c.s);
            }
            if state.0 {
                s.push_str("-]");
            }
            if state.1 {
                s.push_str("+}");
            }
            s.push('\n');
        }
        (s, at)
    }

    #[test]
    fn the_same_text_has_no_changes() {
        let src = "# T\n\nSome text.\n\n- a\n- b\n";
        let (s, at) = shown(src, src, 40);
        assert!(at.is_empty());
        assert!(!s.contains("[-") && !s.contains("{+"), "{s}");
    }

    #[test]
    fn words_change_in_place_and_wrap_again() {
        let old = "Intro.\n\nThe parser runs first and the cache comes later on.\n\nEnd.\n";
        let new = "Intro.\n\nThe parser runs second and the cache comes later on today.\n\nEnd.\n";
        let (s, at) = shown(old, new, 30);
        assert_eq!(at.len(), 1, "{s}");
        assert!(s.contains("[-first-] {+second+}"), "{s}");
        assert!(s.contains("[-on.-]\n{+on today.+}"), "{s}");
        assert!(
            s.lines().all(|l| l
                .replace(['[', ']', '{', '}', '-', '+'], "")
                .chars()
                .count()
                <= 30),
            "{s}"
        );
    }

    #[test]
    fn blocks_added_and_removed() {
        let old = "One.\n\nTwo goes away.\n\nThree.\n";
        let new = "One.\n\nThree.\n\nFour is new.\n";
        let (s, at) = shown(old, new, 40);
        assert_eq!(at.len(), 2, "{s}");
        assert!(s.contains("[-Two goes away.-]"), "{s}");
        assert!(s.contains("{+Four is new.+}"), "{s}");
        let two = s.find("Two").unwrap();
        assert!(
            s.find("One").unwrap() < two && two < s.find("Three").unwrap(),
            "in place: {s}"
        );
    }

    #[test]
    fn list_items_keep_their_bullets() {
        let old = "- apples\n- pears that are ripe and ready to eat now\n- plums\n";
        let new = "- apples\n- pears that are green and ready to eat soon\n- plums\n";
        let (s, _) = shown(old, new, 30);
        assert!(
            s.contains("• pears that are [-ripe-] {+green+}\n  and"),
            "{s}"
        );
        assert!(s.contains("• apples\n") && s.contains("• plums"), "{s}");
    }

    #[test]
    fn pictures_are_remembered_as_read() {
        let dir = std::env::temp_dir().join(format!("mog-test-pics-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let md = dir.join("a.md");
        let src = "Intro\n\n![cat](p.png)\n";
        std::fs::write(&md, src).unwrap();
        std::fs::write(dir.join("p.png"), "one").unwrap();
        save(&md, src);
        assert_eq!(as_read(&md, src), src, "unchanged");
        // Replaced: the version read shows the copy kept of it.
        std::fs::write(dir.join("p.png"), "a new one").unwrap();
        let read = as_read(&md, src);
        let copy = read
            .split("](<")
            .nth(1)
            .and_then(|r| r.split('>').next())
            .expect("points to a copy");
        assert_eq!(std::fs::read_to_string(copy).unwrap(), "one");
        assert!(
            !copy.starts_with(dir.to_str().unwrap()),
            "not next to the file"
        );
        // Read again: the new one is what was read.
        save(&md, src);
        assert_eq!(as_read(&md, src), src);
        // A file read before pictures were remembered gets them now.
        let (file, _) = entry(&md).unwrap();
        std::fs::remove_file(pictures_file(&file)).unwrap();
        assert_eq!(baseline(Some(&md), src), src);
        assert!(pictures_file(&file).exists());
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(cache_dir().unwrap());
    }

    #[test]
    fn changed_pictures_flip() {
        use crate::layout::Hooks;
        use crate::raster::Img;
        use std::rc::Rc;
        // Pictures two lines high, numbered by their file.
        struct Pic;
        impl Hooks for Pic {
            fn heading(&mut self, _: &str, _: u8, _: usize) -> Option<Frag> {
                None
            }
            fn diagram(&mut self, _: &str, _: usize) -> Result<Frag, String> {
                Err(String::new())
            }
            fn picture(&mut self, dest: &str, _: &str, _: usize) -> Result<Frag, String> {
                let img = Rc::new(Img {
                    id: dest.len() as u32,
                    sent: Default::default(),
                    render: Box::new(|| image::RgbaImage::new(1, 1)),
                });
                Ok(Frag::image(2, 4, img, ""))
            }
        }
        let drawn = |s: &str| {
            Layouter {
                src: s,
                hooks: Some(&mut Pic),
                centre: false,
            }
            .layout(40)
        };
        let (old, new) = (
            "Intro\n\n![a](o.png)\n\nAfter.\n",
            "Intro\n\n![a](new.png)\n\nAfter.\n",
        );
        let flip = |before: bool| {
            let mut f = drawn(new);
            let mut lay = |s: &str| drawn(s);
            let at = mark(
                &mut f,
                &blocks(new),
                &page(old, 40),
                &blocks(old),
                40,
                true,
                &|s| page(s, 40),
                Some(Pics {
                    before,
                    key: "F".into(),
                    lay: &mut lay,
                }),
            );
            (f, at)
        };
        // As it is: a line saying it changed, then the new picture, and
        // nothing struck through.
        let (f, at) = flip(false);
        let l = f.lines.iter().position(|l| l.flip).expect("a line above");
        assert_eq!(at, [l]);
        assert!(
            f.lines[l]
                .plain()
                .contains("changed since you last read it · F")
        );
        assert_eq!(f.images.len(), 1);
        assert_eq!((f.images[0].img.id, f.images[0].line), (7, l + 1));
        assert!(!f.lines.iter().flat_map(|l| &l.cells).any(|c| c.st.removed));
        let after = |f: &Frag| f.lines.iter().position(|l| l.plain() == "After.");
        let now = after(&f);
        // As it was: the old picture in its place.
        let (f, _) = flip(true);
        assert_eq!(after(&f), now, "the same size: what follows stays put");
        let l = f.lines.iter().position(|l| l.flip).unwrap();
        assert!(f.lines[l].plain().contains("as it was"));
        assert!(f.lines[l].cells.iter().any(|c| c.st.was && !c.st.removed));
        assert_eq!(f.images.len(), 1);
        assert_eq!((f.images[0].img.id, f.images[0].line), (5, l + 1));
    }

    #[test]
    fn tables_and_code_change_by_line() {
        let old = "| a | b |\n|---|---|\n| 1 | 2 |\n| 5 | 6 |\n\n```\nlet x = 1;\n```\n";
        let new = "| a | b |\n|---|---|\n| 1 | 3 |\n| 5 | 6 |\n| 7 | 8 |\n\n```\nlet x = 1;\nlet y = 2;\n```\n";
        let mut f = page(new, 40);
        let at = mark(
            &mut f,
            &blocks(new),
            &page(old, 40),
            &blocks(old),
            40,
            true,
            &|s| page(s, 40),
            None,
        );
        assert_eq!(at.len(), 2, "each changed block");
        let t = &f.tables[0];
        assert_eq!(t.text.len(), 4, "header, 1 changed, 5 6, 7 8");
        assert_eq!(t.text[1], ["1", "3"], "copied as it is now");
        let (s, _) = shown(old, new, 40);
        // Only the changed cells are marked; rules and padding are not.
        assert!(s.contains("[-2-] {+3+}"), "{s}");
        assert!(!s.contains("[-1"), "the same cell: {s}");
        assert!(s.contains("{+7+}") && s.contains("{+8+}"), "{s}");
        assert!(!s.contains("[-─") && !s.contains("{+│"), "{s}");
        assert!(
            s.contains("{+let y = 2;+}") && !s.contains("[-let x"),
            "{s}"
        );
    }

    #[test]
    fn table_cells_change_word_by_word() {
        assert_eq!(row_cells(r"| a \| b | `c` |"), [r"a \| b", "`c`"]);
        let old = "| k | v |\n|---|---|\n| x | the **fast** parser |\n";
        let new = "| k | v |\n|---|---|\n| x | the **slow** parser |\n";
        let (s, at) = shown(old, new, 60);
        assert_eq!(at.len(), 1);
        assert!(s.contains("the [-fast-] {+slow+} parser"), "{s}");
        // A cell past the header's is not shown, so nothing changed.
        let wider = "| k | v |\n|---|---|\n| x | the **fast** parser | extra |\n";
        let (s, _) = shown(old, wider, 60);
        assert_eq!(s.matches(" x ").count(), 1, "{s}");
        assert!(!s.contains("[-") && !s.contains("{+"), "{s}");
    }

    #[test]
    fn the_source_view_changes_by_line() {
        let old = "# T\n\nfirst line\nsecond line\n";
        let new = "# T\n\nfirst line\nsecond row\nthird\n";
        let mut f = source_frag(new, 40);
        let at = mark(
            &mut f,
            &source_lines(new),
            &source_frag(old, 40),
            &source_lines(old),
            40,
            false,
            &|s| source_frag(s, 40),
            None,
        );
        assert_eq!(at.len(), 1);
        let text: Vec<String> = f.lines.iter().map(|l| l.plain()).collect();
        assert!(text.contains(&"second line row".to_string()), "{text:?}");
        let marked = |m: fn(&Style) -> bool| -> String {
            f.lines
                .iter()
                .flat_map(|l| &l.cells)
                .filter(|c| m(&c.st))
                .map(|c| c.s.as_str())
                .collect()
        };
        assert_eq!(marked(|st| st.removed), "line");
        assert_eq!(marked(|st| st.added), "rowthird");
    }

    #[test]
    fn read_versions_are_kept_per_file() {
        let p = Path::new("/nowhere/plan.md");
        let q = Path::new("/nowhere/other.md");
        assert_eq!(baseline(Some(p), "v1"), "v1", "first read");
        assert_eq!(baseline(Some(p), "v2"), "v1", "still the one read");
        save(p, "v2");
        assert_eq!(load(p).as_deref(), Some("v2"));
        assert_eq!(load(q), None);
        assert_eq!(baseline(None, "piped"), "piped");
        let _ = std::fs::remove_dir_all(cache_dir().unwrap());
    }
}
