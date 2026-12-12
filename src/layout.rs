//! Markdown to a grid of styled cells, with hooks for parts drawn as images.

use std::rc::Rc;

use comrak::nodes::{AstNode, ListType, NodeValue, TableAlignment};
use comrak::{Arena, Options, parse_document};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::raster::Img;

/// Text attributes; equal styles are merged into one SGR run.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub under: bool,
    pub code: bool,
    pub dim: bool,
    pub accent: bool,
    /// Reverse video, for the mouse selection.
    pub mark: bool,
    /// A search match: 1 for any, 2 for the current one.
    pub found: u8,
    /// Kept in the terminal for copying but not drawn (SGR 8), as text
    /// under a transparent picture is.
    pub hidden: bool,
    /// A picture in a line of text, one line high: the id of its image.
    /// Its cell holds its alt text, hidden under it, to search and copy.
    pub pic: u32,
    /// A border, such as a table rule or a quote bar: drawn in a colour
    /// between the text and the background.
    pub line: bool,
    /// A comment band: a background in a dark highlighter yellow.
    pub band: bool,
    /// Text that has a comment: highlighter yellow behind it.
    pub hilite: bool,
    /// The cursor in a comment being edited.
    pub cursor: bool,
    /// New since the file was last read: tinted green.
    pub added: bool,
    /// Gone since the file was last read: struck through.
    pub removed: bool,
    /// In the colours of removed text, not struck through: the line over a
    /// picture shown as it was.
    pub was: bool,
    /// A comment's number by the text it is about: shown, but not part of
    /// the text, so never copied or searched.
    pub tag: bool,
    /// The mode's block on the bottom line: 1 normal, 2 insert, 3 visual,
    /// 4 command.
    pub mode: u8,
    /// Text of the comment being written.
    pub editing: bool,
    /// A key named in a hint, in the key style, among dim words.
    pub key: bool,
    /// A background with this percent of the text colour mixed in, for
    /// the boxes of the status line and the rows of tables.
    pub shade: u8,
    /// A text colour with this percent of the text colour mixed into the
    /// background, for the half blocks that lead into those boxes.
    pub ink: u8,
    /// A terminal palette colour, 0 to 255.
    pub fg: Option<u8>,
    pub link: Option<Rc<str>>,
}

impl Style {
    fn with(&self, f: impl FnOnce(&mut Style)) -> Style {
        let mut s = self.clone();
        f(&mut s);
        s
    }
}

/// One grapheme cluster.
#[derive(Clone, Debug, PartialEq)]
pub struct Cell {
    pub s: String,
    pub w: usize,
    pub st: Style,
}

#[derive(Clone, Default, Debug)]
pub struct Line {
    pub cells: Vec<Cell>,
    /// Index of the top-level block, used to keep the view anchored.
    pub src: usize,
    /// Extend the code background to `fill_w` columns.
    pub fill: bool,
    pub fill_w: usize,
    /// A comment band: filled with the band's tint, not code's.
    pub band: bool,
    /// Text that is searched but not drawn, such as what did not fit under
    /// a picture.
    pub extra: String,
    /// Which of a table's rules this is, if one.
    pub edge: Edge,
    /// The line above a changed picture, saying so.
    pub flip: bool,
}

/// A table's rules. Over shaded rows, the first is drawn at the bottom of
/// its row and the last at the top, against the rows, so no strip of
/// background shows between; the header's is drawn on its shade, with its
/// crossings, so the header is one box down to it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Edge {
    #[default]
    None,
    /// Above the header.
    Top,
    /// Under the header.
    Head,
    /// Under the last row.
    Bottom,
}

impl Edge {
    /// How the rule is drawn over shaded rows: the glyph in place of its
    /// own, if any, and the shade behind it.
    pub fn shaded(self) -> Option<(Option<&'static str>, u8)> {
        match self {
            Edge::None => None,
            Edge::Top => Some((Some("▁"), 0)),
            Edge::Head => Some((None, TABLE_SHADES[0])),
            Edge::Bottom => Some((Some("▔"), 0)),
        }
    }
}

impl Line {
    pub fn plain(&self) -> String {
        self.cells.iter().map(|c| c.s.as_str()).collect()
    }

    /// The drawn text and the extra text, for searching.
    pub fn searchable(&self) -> String {
        let mut s = self.plain();
        if !self.extra.is_empty() {
            s.push(' ');
            s.push_str(&self.extra);
        }
        s
    }
}

/// An image covering `rows` x `cols` cells at (`line`, `col`) of the document.
#[derive(Clone)]
pub struct Placed {
    pub line: usize,
    pub col: usize,
    pub rows: usize,
    pub cols: usize,
    pub img: Rc<Img>,
    /// What copying the picture gives, such as a diagram's source; empty
    /// when the text under it is enough.
    pub text: String,
    /// What it was drawn from, at full size, for the viewer: diagrams and
    /// images, not headings.
    pub zoom: Option<Rc<Zoom>>,
}

/// A picture as rendered, before it was sized down to fit the page.
pub struct Zoom {
    pub px: std::sync::Arc<image::RgbaImage>,
    /// Device pixels per CSS pixel in `px`.
    pub scale: f32,
    /// What it is cached by.
    pub key: String,
    /// Renders it again at another scale, sharp when zoomed in past `px`:
    /// diagrams, which are drawn from vectors; not pictures.
    pub again: Option<Again>,
}

/// Renders a picture at a scale, in device pixels per CSS pixel.
pub type Again = std::sync::Arc<dyn Fn(f32) -> Result<image::RgbaImage, String> + Send + Sync>;

/// Where a table's cells are, so a selection can follow them.
#[derive(Clone, Debug, Default)]
pub struct Table {
    /// The document line of its top rule.
    pub line: usize,
    /// Its lines, rules included.
    pub lines: usize,
    /// The first line of each row's text, relative to `line`, and how many
    /// lines it takes.
    pub rows: Vec<(usize, usize)>,
    /// The screen columns of each column, start inclusive, end exclusive.
    pub cols: Vec<(usize, usize)>,
    /// Each cell's text, unwrapped.
    pub text: Vec<Vec<String>>,
}

impl Table {
    /// The cell (row, column) under document line `i`, column `x`. A rule
    /// belongs to the row above it, and the top rule to the first row.
    pub fn cell_at(&self, i: usize, x: usize) -> Option<(usize, usize)> {
        let rel = i.checked_sub(self.line).filter(|&r| r < self.lines)?;
        let r = self.rows.iter().rposition(|&(s, _)| s <= rel).unwrap_or(0);
        let c = self
            .cols
            .iter()
            .position(|&(_, e)| x < e)
            .unwrap_or(self.cols.len().saturating_sub(1));
        Some((r, c))
    }

    /// Whether document line `i` holds text of row `r`.
    pub fn in_row(&self, r: usize, i: usize) -> bool {
        let (s, n) = self.rows[r];
        (self.line + s..self.line + s + n).contains(&i)
    }
}

/// A laid-out piece of the document.
#[derive(Clone, Default)]
pub struct Frag {
    pub lines: Vec<Line>,
    pub images: Vec<Placed>,
    pub tables: Vec<Table>,
}

impl Frag {
    /// A block of `rows` lines covered by one image. `text` goes underneath,
    /// wrapped to the image's width, so it can be searched and copied; all of it
    /// is also searched as one line, including what does not fit.
    pub fn image(rows: usize, cols: usize, img: Rc<Img>, text: &str) -> Frag {
        let mut lines = vec![Line::default(); rows];
        let mut wrapped = text
            .lines()
            .map(str::trim_end)
            .filter(|l| !l.trim().is_empty())
            .flat_map(|l| wrap(&cells(l, &Style::default()), cols));
        for ln in lines.iter_mut() {
            match wrapped.next() {
                Some(cs) => ln.cells = cs,
                None => break,
            }
        }
        if let Some(last) = lines.last_mut() {
            // All of it, unwrapped, so words split by wrapping are found too.
            last.extra = clean(&text.split_whitespace().collect::<Vec<_>>().join(" "));
        }
        Frag {
            tables: Vec::new(),
            lines,
            images: vec![Placed {
                line: 0,
                col: 0,
                rows,
                cols,
                img,
                text: text
                    .trim_end()
                    .lines()
                    .map(clean)
                    .collect::<Vec<_>>()
                    .join("\n"),
                zoom: None,
            }],
        }
    }

    pub fn append(&mut self, g: Frag) {
        let base = self.lines.len();
        self.images.extend(g.images.into_iter().map(|mut p| {
            p.line += base;
            p
        }));
        self.tables.extend(g.tables.into_iter().map(|mut t| {
            t.line += base;
            t
        }));
        self.lines.extend(g.lines);
    }

    pub fn blank(&mut self) {
        self.lines.push(Line::default());
    }

    /// Centres a block `cols` wide in `w` columns, as for a picture.
    pub fn centred(self, cols: usize, w: usize) -> Frag {
        let pad = cells(&" ".repeat(w.saturating_sub(cols) / 2), &Style::default());
        self.prefix(&pad, &pad)
    }

    fn prefix(mut self, first: &[Cell], rest: &[Cell]) -> Frag {
        for (i, ln) in self.lines.iter_mut().enumerate() {
            let p = if i == 0 { first } else { rest };
            ln.cells.splice(0..0, p.iter().cloned());
            if ln.fill {
                ln.fill_w += width(p);
            }
        }
        for im in &mut self.images {
            im.col += width(rest);
        }
        let dx = width(rest);
        for t in &mut self.tables {
            for c in &mut t.cols {
                *c = (c.0 + dx, c.1 + dx);
            }
        }
        self
    }
}

pub fn width(cs: &[Cell]) -> usize {
    cs.iter().map(|c| c.w).sum()
}

/// Drops control characters so documents cannot inject escape sequences.
pub fn clean(s: &str) -> String {
    s.replace('\t', "    ")
        .chars()
        .filter(|&c| !(c < '\u{20}' || ('\u{7f}'..'\u{a0}').contains(&c)))
        .collect()
}

/// A key in a hint, for `hint_cells`.
pub fn key(k: &str) -> String {
    format!("\u{1}{k}\u{2}")
}

/// A hint's cells: what `key` marks in the key style, the words around it
/// dim, both over `st`.
pub fn hint_cells(s: &str, st: &Style) -> Vec<Cell> {
    let dim = Style {
        dim: true,
        ..st.clone()
    };
    let key = Style {
        key: true,
        ..st.clone()
    };
    let mut out = Vec::new();
    for (i, part) in s.split(['\u{1}', '\u{2}']).enumerate() {
        out.extend(cells(part, if i % 2 == 1 { &key } else { &dim }));
    }
    out
}

pub fn cells(s: &str, st: &Style) -> Vec<Cell> {
    clean(s)
        .graphemes(true)
        .map(|g| Cell {
            s: g.to_string(),
            w: g.width().min(2),
            st: st.clone(),
        })
        .collect()
}

fn hard_break() -> Cell {
    Cell {
        s: "\n".into(),
        w: 0,
        st: Style::default(),
    }
}

/// Breaks cells greedily at spaces, splitting words that are too long.
pub fn wrap(cs: &[Cell], w: usize) -> Vec<Vec<Cell>> {
    let w = w.max(1);
    let mut out = Vec::new();
    let mut line: Vec<Cell> = Vec::new();
    let mut word: Vec<Cell> = Vec::new();
    let flush = |line: &mut Vec<Cell>, word: &mut Vec<Cell>, out: &mut Vec<Vec<Cell>>| {
        if word.is_empty() {
            return;
        }
        if width(line) + width(word) > w && !line.is_empty() {
            out.push(trim_right(std::mem::take(line)));
        }
        for c in word.drain(..) {
            if width(line) + c.w > w && !line.is_empty() {
                out.push(std::mem::take(line));
            }
            line.push(c);
        }
    };
    for c in cs {
        match c.s.as_str() {
            "\n" => {
                flush(&mut line, &mut word, &mut out);
                out.push(trim_right(std::mem::take(&mut line)));
            }
            " " => {
                flush(&mut line, &mut word, &mut out);
                if !line.is_empty() && width(&line) < w {
                    line.push(c.clone());
                }
            }
            _ => word.push(c.clone()),
        }
    }
    flush(&mut line, &mut word, &mut out);
    if !line.is_empty() || out.is_empty() {
        out.push(trim_right(line));
    }
    out
}

fn trim_right(mut cs: Vec<Cell>) -> Vec<Cell> {
    while cs.last().is_some_and(|c| c.s == " ") {
        cs.pop();
    }
    cs
}

/// Draws parts of the document as images. Each method may decline, in which
/// case text is used.
pub trait Hooks {
    /// A level 1, 2 or 3 heading.
    fn heading(&mut self, text: &str, level: u8, w: usize) -> Option<Frag>;
    /// A Mermaid block; `Err` holds a note shown above the source.
    fn diagram(&mut self, src: &str, w: usize) -> Result<Frag, String>;
    /// An image alone in its paragraph; `Err` holds a note, possibly empty,
    /// shown above the alt text.
    fn picture(&mut self, dest: &str, alt: &str, w: usize) -> Result<Frag, String>;
    /// An image inside text, one line high: its image's id and how many
    /// columns it takes. `Err` while it loads or when it cannot be drawn,
    /// and it stays text.
    fn inline_picture(&mut self, _dest: &str) -> Result<(u32, usize), String> {
        Err(String::new())
    }
}

pub struct Layouter<'a> {
    pub src: &'a str,
    pub hooks: Option<&'a mut dyn Hooks>,
    /// Centre tables, as pictures are.
    pub centre: bool,
}

type Node<'a> = &'a AstNode<'a>;

pub fn options() -> Options<'static> {
    let mut o = Options::default();
    o.extension.strikethrough = true;
    o.extension.table = true;
    o.extension.autolink = true;
    o.extension.tasklist = true;
    // YAML front matter, as skills and static sites have.
    o.extension.front_matter_delimiter = Some("---".into());
    // Any character between the brackets, for alternate checkboxes.
    o.parse.relaxed_tasklist_matching = true;
    o
}

impl Layouter<'_> {
    pub fn layout(&mut self, w: usize) -> Frag {
        let arena = Arena::new();
        let doc = parse_document(&arena, self.src, &options());
        let mut f = Frag::default();
        for (i, n) in doc.children().enumerate() {
            if i > 0 {
                f.lines.push(Line {
                    src: i - 1,
                    ..Line::default()
                });
            }
            let mut b = self.block(n, w);
            for ln in &mut b.lines {
                ln.src = i;
            }
            f.append(b);
        }
        f
    }

    fn children<'n>(&mut self, n: Node<'n>, w: usize, tight: bool) -> Frag {
        let mut f = Frag::default();
        for (i, c) in n.children().enumerate() {
            if i > 0 && !tight {
                f.blank();
            }
            f.append(self.block(c, w));
        }
        f
    }

    fn block<'n>(&mut self, n: Node<'n>, w: usize) -> Frag {
        let w = w.max(1);
        let value = n.data.borrow().value.clone();
        match value {
            NodeValue::Heading(h) => {
                let st = Style {
                    bold: true,
                    accent: true,
                    under: h.level <= 3,
                    italic: h.level >= 5,
                    ..Style::default()
                };
                let text = self.inline(n, &st);
                if h.level <= 3 {
                    let plain = Line {
                        cells: text.clone(),
                        ..Line::default()
                    }
                    .plain();
                    if let Some(f) = self
                        .hooks
                        .as_mut()
                        .and_then(|k| k.heading(&plain, h.level, w))
                    {
                        return f;
                    }
                }
                text_frag(&text, w)
            }
            NodeValue::BlockQuote | NodeValue::MultilineBlockQuote(_) => {
                let bar = cells(
                    "│ ",
                    &Style {
                        line: true,
                        ..Style::default()
                    },
                );
                let mut f = self.children(n, w.saturating_sub(2), false);
                // Quoted prose is italic; code inside a quote stays upright.
                for c in f.lines.iter_mut().flat_map(|l| &mut l.cells) {
                    c.st.italic |= !c.st.code;
                }
                f.prefix(&bar, &bar)
            }
            NodeValue::List(list) => self.list(n, list.list_type, list.start, list.tight, w),
            NodeValue::ThematicBreak(_) => text_frag(
                &cells(
                    &"─".repeat(w),
                    &Style {
                        line: true,
                        ..Style::default()
                    },
                ),
                w,
            ),
            NodeValue::CodeBlock(cb) => {
                let lang = cb.info.split_whitespace().next().unwrap_or("");
                if cb.fenced
                    && lang.eq_ignore_ascii_case("mermaid")
                    && let Some(hooks) = self.hooks.as_mut()
                {
                    match hooks.diagram(&cb.literal, w) {
                        Ok(f) => return f,
                        Err(note) => {
                            let mut f = text_frag(&cells(&note, &note_style()), w);
                            f.append(code_frag(&cb.literal, "", w));
                            return f;
                        }
                    }
                }
                code_frag(&cb.literal, lang, w)
            }
            // Front matter is the file's settings, not its text: shown as
            // the YAML it is, without its --- lines.
            NodeValue::FrontMatter(fm) => {
                let mut lines: Vec<&str> = fm.trim_end().lines().collect();
                if lines.first().is_some_and(|l| l.trim() == "---") {
                    lines.remove(0);
                }
                if lines.last().is_some_and(|l| l.trim() == "---") {
                    lines.pop();
                }
                let mut body = lines.join("\n");
                body.push('\n');
                // Its values are mostly prose: wrapped at words, under
                // their line's indent and two more.
                let mut f = Frag::default();
                for ln in code_frag(&body, "yaml", usize::MAX).lines {
                    let indent = ln.cells.iter().take_while(|c| c.s == " ").count();
                    let hang = (indent + 2).min(w / 2);
                    let pad = |n: usize| {
                        cells(
                            &" ".repeat(n),
                            &Style {
                                code: true,
                                ..Style::default()
                            },
                        )
                    };
                    let rows = wrap(&ln.cells[indent..], w.saturating_sub(hang).max(1));
                    for (k, row) in rows.into_iter().enumerate() {
                        let mut cs = pad(if k == 0 { indent } else { hang });
                        cs.extend(row);
                        f.lines.push(Line {
                            cells: cs,
                            fill: true,
                            fill_w: w,
                            ..Line::default()
                        });
                    }
                }
                f
            }
            NodeValue::HtmlBlock(h) => {
                let mut f = Frag::default();
                for s in h.literal.trim_end_matches('\n').split('\n') {
                    f.append(text_frag(
                        &cells(
                            s,
                            &Style {
                                dim: true,
                                ..Style::default()
                            },
                        ),
                        w,
                    ));
                }
                f
            }
            NodeValue::Table(t) => self.table(n, &t.alignments, w),
            NodeValue::Paragraph => {
                if let Some(row) = picture_row(n)
                    && let Some(hooks) = self.hooks.as_mut()
                {
                    // Each drawn, or failing that its text; all as text
                    // while any is still loading.
                    let mut items = Vec::new();
                    for (dest, alt) in &row {
                        match hooks.picture(dest, alt, w) {
                            Ok(f) => match f.images.into_iter().next() {
                                Some(p) => items.push(Ok((p, alt.clone()))),
                                None => items.push(Err(alt.clone())),
                            },
                            Err(note) if note.starts_with("loading") => {
                                let mut f = text_frag(&cells(&note, &note_style()), w);
                                f.append(text_frag(&self.inline(n, &Style::default()), w));
                                return f;
                            }
                            Err(_) => items.push(Err(alt.clone())),
                        }
                    }
                    return pictures_in_a_row(items, w, self.centre);
                }
                if let Some((dest, alt)) = standalone(n)
                    && let Some(hooks) = self.hooks.as_mut()
                {
                    let note = match hooks.picture(&dest, &alt, w) {
                        Ok(f) => return f,
                        Err(note) => note,
                    };
                    let mut f = Frag::default();
                    if !note.is_empty() {
                        f = text_frag(&cells(&note, &note_style()), w);
                    }
                    f.append(text_frag(&self.inline(n, &Style::default()), w));
                    return f;
                }
                text_frag(&self.inline(n, &Style::default()), w)
            }
            v if !v.contains_inlines()
                && n.first_child()
                    .is_some_and(|c| c.data.borrow().value.block()) =>
            {
                self.children(n, w, false)
            }
            _ => text_frag(&self.inline(n, &Style::default()), w),
        }
    }

    fn list<'n>(
        &mut self,
        n: Node<'n>,
        kind: ListType,
        start: usize,
        tight: bool,
        w: usize,
    ) -> Frag {
        let mut f = Frag::default();
        for (i, c) in n.children().enumerate() {
            let (mark, mark_st, text_st) = match &c.data.borrow().value {
                NodeValue::TaskItem(t) => task(t.symbol),
                _ if kind == ListType::Ordered => (format!("{}. ", start + i), accent(), None),
                _ => ("• ".to_string(), accent(), None),
            };
            let m = cells(&mark, &mark_st);
            let pad = cells(&" ".repeat(width(&m)), &Style::default());
            if i > 0 && !tight {
                f.blank();
            }
            let mut item = self.children(c, w.saturating_sub(width(&m)), tight);
            if item.lines.is_empty() {
                item.blank();
            }
            if let Some(f) = text_st {
                for c in item.lines.iter_mut().flat_map(|l| l.cells.iter_mut()) {
                    f(&mut c.st);
                }
            }
            f.append(item.prefix(&m, &pad));
        }
        f
    }

    fn inline<'n>(&mut self, n: Node<'n>, st: &Style) -> Vec<Cell> {
        let mut out = Vec::new();
        for c in n.children() {
            let value = c.data.borrow().value.clone();
            match value {
                NodeValue::Text(t) => out.extend(cells(&t, st)),
                NodeValue::SoftBreak => out.extend(cells(" ", st)),
                NodeValue::LineBreak => out.push(hard_break()),
                NodeValue::Code(code) => {
                    out.extend(cells(&code.literal, &st.with(|s| s.code = true)))
                }
                NodeValue::Emph(_) => out.extend(self.inline(c, &st.with(|s| s.italic = true))),
                NodeValue::Strong(_) => out.extend(self.inline(c, &st.with(|s| s.bold = true))),
                NodeValue::Strikethrough(_) => {
                    out.extend(self.inline(c, &st.with(|s| s.strike = true)))
                }
                NodeValue::Link(l) => {
                    let s = st.with(|s| {
                        s.under = true;
                        s.link = safe_url(&l.url).map(Rc::from);
                    });
                    out.extend(self.inline(c, &s));
                }
                NodeValue::Image(l)
                    if let Some(Ok((id, cols))) =
                        self.hooks.as_mut().map(|h| h.inline_picture(&l.url)) =>
                {
                    // One cell as wide as the picture, holding its alt text.
                    let alt: String = text_of(c)
                        .chars()
                        .map(|ch| {
                            if unicode_width::UnicodeWidthChar::width(ch) == Some(1) {
                                ch
                            } else {
                                ' '
                            }
                        })
                        .chain(std::iter::repeat(' '))
                        .take(cols)
                        .collect();
                    out.push(Cell {
                        s: alt,
                        w: cols,
                        st: st.with(|s| {
                            s.pic = id;
                            s.hidden = true;
                        }),
                    });
                }
                NodeValue::Image(_) => {
                    let s = st.with(|s| s.dim = true);
                    out.extend(cells("[image: ", &s));
                    out.extend(self.inline(c, &s));
                    out.extend(cells("]", &s));
                }
                // <br> breaks the line, as in table cells, where Markdown
                // has no other way to.
                NodeValue::HtmlInline(h)
                    if matches!(
                        h.to_ascii_lowercase().replace(' ', "").as_str(),
                        "<br>" | "<br/>"
                    ) =>
                {
                    out.push(hard_break())
                }
                NodeValue::HtmlInline(h) | NodeValue::Raw(h) => {
                    out.extend(cells(&h, &st.with(|s| s.dim = true)))
                }
                _ => out.extend(self.inline(c, st)),
            }
        }
        out
    }

    fn table<'n>(&mut self, n: Node<'n>, align: &[TableAlignment], w: usize) -> Frag {
        let mut rows: Vec<Vec<Vec<Cell>>> = Vec::new();
        for r in n.children() {
            let head = matches!(r.data.borrow().value, NodeValue::TableRow(ref t) if t.header);
            let st = Style {
                bold: head,
                ..Style::default()
            };
            rows.push(r.children().map(|c| self.inline(c, &st)).collect());
        }
        let n = align.len();
        let mut ws = vec![1usize; n];
        for row in &rows {
            for (i, c) in row.iter().enumerate().take(n) {
                // The widest of its lines, for a cell with <br>s.
                for part in c.split(|c| c.s == "\n") {
                    ws[i] = ws[i].max(width(part));
                }
            }
        }
        // Spaces on each side of a column separator, and at the outer edges,
        // where the rules reach past the text.
        let pad = |i: usize| {
            (
                if i == 0 { EDGE } else { PAD },
                if i + 1 == n { EDGE } else { PAD },
            )
        };
        let mut total = (2 * PAD + 1) * n.saturating_sub(1) + 2 * EDGE + ws.iter().sum::<usize>();
        // A table keeps a column clear on each side: terminals paint the
        // background of the pane's edge columns on into its padding, so
        // shaded rows there would reach past the rules.
        let room = w.saturating_sub(2);
        while total > room {
            // Shrink the widest column.
            let k = (0..n).fold(0, |k, i| if ws[i] > ws[k] { i } else { k });
            if ws[k] <= 3 {
                break; // cannot fit; the pager clips it
            }
            ws[k] -= 1;
            total -= 1;
        }
        let dim = Style {
            line: true,
            ..Style::default()
        };
        let rule = |line: &str, cross: &str, edge: Edge| {
            let parts: Vec<String> = (0..n)
                .map(|i| {
                    let (l, r) = pad(i);
                    line.repeat(ws[i] + l + r)
                })
                .collect();
            Line {
                cells: cells(&parts.join(cross), &dim),
                edge,
                ..Line::default()
            }
        };
        let mut x = 0;
        let spans = (0..n)
            .map(|i| {
                let (l, r) = pad(i);
                let s = (x, x + l + ws[i] + r);
                x = s.1 + 1;
                s
            })
            .collect();
        let text = rows
            .iter()
            .map(|row| {
                (0..n)
                    .map(|i| {
                        row.get(i)
                            .map(|c| c.iter().map(|c| c.s.as_str()).collect::<String>())
                            .unwrap_or_default()
                            .replace(['\t', '\n'], " ")
                            .trim()
                            .to_string()
                    })
                    .collect()
            })
            .collect();
        let mut f = Frag::default();
        let mut t = Table {
            cols: spans,
            text,
            ..Table::default()
        };
        f.lines.push(rule("─", "┬", Edge::Top));
        for (ri, row) in rows.iter().enumerate() {
            let cols: Vec<Vec<Vec<Cell>>> = (0..n)
                .map(|i| row.get(i).map(|c| wrap(c, ws[i])).unwrap_or_default())
                .collect();
            let h = cols.iter().map(Vec::len).max().unwrap_or(0).max(1);
            t.rows.push((f.lines.len(), h));
            for y in 0..h {
                let mut ln = Vec::new();
                for (i, col) in cols.iter().enumerate() {
                    let c = col.get(y).map(Vec::as_slice).unwrap_or_default();
                    let gap = ws[i].saturating_sub(width(c));
                    let left = match align[i] {
                        TableAlignment::Right => gap,
                        TableAlignment::Center => gap / 2,
                        _ => 0,
                    };
                    let (l, r) = pad(i);
                    if i > 0 {
                        ln.extend(cells("│", &dim));
                    }
                    ln.extend(cells(&" ".repeat(left + l), &Style::default()));
                    ln.extend_from_slice(c);
                    if i + 1 < n {
                        ln.extend(cells(&" ".repeat(gap - left + r), &Style::default()));
                    }
                }
                // Rows are shaded across the table, to read along: the
                // header most, then body rows in turn, a little and less.
                let shade = match ri {
                    0 => TABLE_SHADES[0],
                    r if r % 2 == 1 => TABLE_SHADES[1],
                    _ => TABLE_SHADES[2],
                };
                let short = total.saturating_sub(width(&ln));
                ln.extend(cells(&" ".repeat(short), &Style::default()));
                for c in &mut ln {
                    c.st.shade = shade;
                }
                f.lines.push(Line {
                    cells: ln,
                    ..Line::default()
                });
            }
            if ri == 0 {
                // The header's rule is heavy.
                f.lines.push(rule("━", "┿", Edge::Head));
            }
        }
        f.lines.push(rule("─", "┴", Edge::Bottom));
        t.lines = f.lines.len();
        f.tables.push(t);
        if self.centre {
            f.centred(total, w)
        } else {
            let gap = cells(" ", &Style::default());
            f.prefix(&gap, &gap)
        }
    }
}

/// How much of the text colour shades a table's header, odd rows and even
/// rows, in percent: slightly off the background, as the status line. The
/// header is as the first row, so its rule runs into that row unbroken.
const TABLE_SHADES: [u8; 3] = [6, 6, 2];

/// Spaces between a table column and a separator.
const PAD: usize = 2;
/// Spaces at a table's outer edges, under the ends of its rules.
const EDGE: usize = 1;

fn accent() -> Style {
    Style {
        accent: true,
        ..Style::default()
    }
}

/// How a task item looks, after the alternate checkboxes of Obsidian's
/// Minimal theme: one plain glyph per state in a palette colour, with the
/// item's text dimmed or struck through when it is settled.
/// A change applied to every cell of an item's text.
type Restyle = fn(&mut Style);

fn task(symbol: Option<char>) -> (String, Style, Option<Restyle>) {
    let fg = |i: u8| Style {
        fg: Some(i),
        ..Style::default()
    };
    let dim = Style {
        dim: true,
        ..Style::default()
    };
    let settled: Restyle = |s| s.dim = true;
    let canceled: Restyle = |s| {
        s.dim = true;
        s.strike = true;
    };
    let (glyph, st, text) = match symbol {
        None | Some(' ') => ("○".to_string(), Style::default(), None),
        Some('/') => ("◐".into(), accent(), None),
        Some('x' | 'X') => ("●".into(), accent(), Some(settled)),
        Some('-') => ("–".into(), dim, Some(canceled)),
        Some('>') => ("→".into(), dim, Some(settled)),
        Some('<') => ("←".into(), dim, Some(settled)),
        Some('*') => ("★".into(), fg(3), None),
        Some('"') => ("“".into(), fg(6), None),
        Some(c @ ('?' | 'k' | 'I')) => (c.into(), fg(3), None),
        Some(c @ ('!' | 'c' | 'f' | 'd' | 'l' | 'b')) => (c.into(), fg(1), None),
        Some(c @ ('S' | 'p' | 'u')) => (c.into(), fg(2), None),
        Some(c @ 'i') => (c.into(), fg(4), None),
        Some(c @ 'w') => (c.into(), fg(5), None),
        Some(c) => (clean(&c.to_string()), accent(), None),
    };
    let bold = Style { bold: true, ..st };
    (format!("{glyph} "), bold, text)
}

fn note_style() -> Style {
    Style {
        dim: true,
        italic: true,
        ..Style::default()
    }
}

fn text_frag(cs: &[Cell], w: usize) -> Frag {
    Frag {
        lines: wrap(cs, w)
            .into_iter()
            .map(|cells| Line {
                cells,
                ..Line::default()
            })
            .collect(),
        ..Frag::default()
    }
}

/// Code lines, coloured when the language is known. Long lines are split
/// rather than word-wrapped, since spacing in code is significant. There is no
/// left padding, so copied code keeps its indentation exactly.
fn code_frag(code: &str, lang: &str, w: usize) -> Frag {
    let st = Style {
        code: true,
        ..Style::default()
    };
    let lines = crate::highlight::highlight(code, lang).unwrap_or_else(|| {
        code.trim_end_matches('\n')
            .split('\n')
            .map(|s| cells(s, &st))
            .collect()
    });
    let mut f = Frag::default();
    for mut rest in lines {
        let mut first = true;
        while first || !rest.is_empty() {
            first = false;
            let (mut n, mut used) = (0, 0);
            while n < rest.len() && (n == 0 || used + rest[n].w <= w) {
                used += rest[n].w;
                n += 1;
            }
            f.lines.push(Line {
                cells: rest.drain(..n).collect(),
                fill: true,
                fill_w: w,
                ..Line::default()
            });
        }
    }
    f
}

/// The pictures of a paragraph that holds two or more and nothing else, as
/// a row of badges does: each possibly a link, with spaces or line breaks
/// between.
fn picture_row(n: Node<'_>) -> Option<Vec<(String, String)>> {
    let mut found = Vec::new();
    for c in n.children() {
        let mut inner = c;
        if let NodeValue::Link(_) = c.data.borrow().value
            && c.children().count() == 1
        {
            inner = c.first_child().unwrap();
        }
        match &inner.data.borrow().value {
            NodeValue::Image(l) => found.push((l.url.clone(), text_of(inner))),
            NodeValue::Text(t) if t.trim().is_empty() => {}
            NodeValue::SoftBreak | NodeValue::LineBreak => {}
            _ => return None,
        }
    }
    (found.len() > 1).then_some(found)
}

/// Pictures side by side, a column apart, in rows as wide as `w`, the
/// tallest setting each row's height; one that could not be drawn is its
/// text. Each row is centred if pictures are.
fn pictures_in_a_row(items: Vec<Result<(Placed, String), String>>, w: usize, centre: bool) -> Frag {
    const GAP: usize = 1;
    // Each item's lines, as wide as it is, and its picture.
    let parts: Vec<(Vec<Vec<Cell>>, usize, Option<Placed>)> = items
        .into_iter()
        .map(|it| match it {
            Ok((p, alt)) => {
                let under = Frag::image(p.rows, p.cols, Rc::clone(&p.img), &alt);
                let lines = under.lines.into_iter().map(|l| l.cells).collect();
                (lines, p.cols, Some(p))
            }
            Err(alt) => {
                let st = Style {
                    dim: true,
                    ..Style::default()
                };
                let cs = cells(&format!("[image: {alt}]"), &st);
                let wide = width(&cs);
                (vec![cs], wide, None)
            }
        })
        .collect();
    let mut f = Frag::default();
    let mut i = 0;
    while i < parts.len() {
        // As many as fit, and at least one.
        let mut n = 1;
        let mut used = parts[i].1;
        while i + n < parts.len() && used + GAP + parts[i + n].1 <= w {
            used += GAP + parts[i + n].1;
            n += 1;
        }
        let row = &parts[i..i + n];
        let h = row.iter().map(|p| p.0.len()).max().unwrap_or(1);
        let left = if centre {
            w.saturating_sub(used) / 2
        } else {
            0
        };
        let top = f.lines.len();
        let mut x = left;
        for (k, (_, wide, pic)) in row.iter().enumerate() {
            if let Some(p) = pic {
                f.images.push(Placed {
                    line: top,
                    col: x,
                    ..p.clone()
                });
            }
            x += wide + if k + 1 < n { GAP } else { 0 };
        }
        for y in 0..h {
            let mut ln = cells(&" ".repeat(left), &Style::default());
            for (k, (lines, wide, _)) in row.iter().enumerate() {
                let cs = lines.get(y).cloned().unwrap_or_default();
                let pad = wide.saturating_sub(width(&cs)) + if k + 1 < n { GAP } else { 0 };
                ln.extend(cs);
                ln.extend(cells(&" ".repeat(pad), &Style::default()));
            }
            f.lines.push(Line {
                cells: trim_right(ln),
                ..Line::default()
            });
        }
        i += n;
    }
    f
}

/// The image destination when an image, possibly inside a link, is all the
/// paragraph holds apart from whitespace.
fn standalone(n: Node<'_>) -> Option<(String, String)> {
    let mut found = None;
    for c in n.children() {
        let mut inner = c;
        if let NodeValue::Link(_) = c.data.borrow().value
            && c.children().count() == 1
        {
            inner = c.first_child().unwrap();
        }
        match &inner.data.borrow().value {
            NodeValue::Image(l) if found.is_none() => found = Some((l.url.clone(), text_of(inner))),
            NodeValue::Text(t) if t.trim().is_empty() => {}
            _ => return None,
        }
    }
    found
}

/// The plain text inside a node, such as an image's alt text.
fn text_of(n: Node<'_>) -> String {
    let mut out = String::new();
    for d in n.descendants() {
        match &d.data.borrow().value {
            NodeValue::Text(t) => out.push_str(t),
            NodeValue::Code(c) => out.push_str(&c.literal),
            NodeValue::SoftBreak | NodeValue::LineBreak => out.push(' '),
            _ => {}
        }
    }
    out
}

/// Only these schemes become OSC 8 hyperlinks.
pub fn safe_url(u: &str) -> Option<String> {
    let u = clean(u);
    let lower = u.to_ascii_lowercase();
    ["http://", "https://", "mailto:"]
        .iter()
        .any(|p| lower.starts_with(p))
        .then_some(u)
}

/// The first source line (0-based) of each top-level block, matching the
/// `src` index that `Layouter::layout` gives its lines.
pub fn block_starts(src: &str) -> Vec<usize> {
    let arena = Arena::new();
    let doc = parse_document(&arena, src, &options());
    doc.children()
        .map(|n| n.data.borrow().sourcepos.start.line.saturating_sub(1))
        .collect()
}

/// The Markdown source itself, coloured as Markdown and wrapped to `w`.
/// Each line's `src` is its 0-based source line.
pub fn source_frag(src: &str, w: usize) -> Frag {
    let plain = || {
        src.trim_end_matches('\n')
            .split('\n')
            .map(|l| cells(l, &Style::default()))
            .collect()
    };
    let lines: Vec<Vec<Cell>> = crate::highlight::highlight(src, "markdown").unwrap_or_else(plain);
    let mut f = Frag::default();
    for (i, mut cs) in lines.into_iter().enumerate() {
        for c in &mut cs {
            c.st.code = false;
        }
        for cells in wrap(&cs, w) {
            f.lines.push(Line {
                cells,
                src: i,
                ..Line::default()
            });
        }
    }
    f
}

/// The plain text layout, as printed by --dump.
pub fn dump(f: &Frag) -> String {
    let mut out = String::new();
    for ln in &f.lines {
        out.push_str(ln.plain().trim_end_matches(' '));
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(src: &str, w: usize) -> Frag {
        Layouter {
            src,
            hooks: None,
            centre: false,
        }
        .layout(w)
    }

    #[test]
    fn no_escape_injection() {
        let src = "# a\x1b]0;x\x07\n\n`\x1b[2J` [l](http://x/\x1b) \u{9b}31m\n\n```\n\x1b_Gx\x1b\\\n```\n";
        for c in dump(&layout(src, 40)).chars() {
            assert!(
                c == '\n' || !(c < '\u{20}' || ('\u{7f}'..'\u{a0}').contains(&c)),
                "control {c:?} leaked"
            );
        }
    }

    #[test]
    fn table_rows_are_shaded_in_turn() {
        let f = layout(
            "| a | b |\n|---|--:|\n| one | 1 |\n| two | 2 |\n| three | 3 |\n",
            40,
        );
        let shades: Vec<Vec<u8>> = f
            .lines
            .iter()
            .map(|l| {
                // Past the column kept clear on the left.
                let mut s: Vec<u8> = l.cells[1..].iter().map(|c| c.st.shade).collect();
                s.dedup();
                s
            })
            .collect();
        // Rule, header, rule, three rows, rule: each row shaded across.
        let [h, odd, even] = TABLE_SHADES;
        assert_eq!(
            shades,
            [
                vec![0],
                vec![h],
                vec![0],
                vec![odd],
                vec![even],
                vec![odd],
                vec![0]
            ]
        );
        let w = |i: usize| width(&f.lines[i].cells);
        assert!((1..6).all(|i| w(i) == w(0)), "rows as wide as the rules");
        // The rules know where they are, to be drawn at their row's edge.
        let edges: Vec<Edge> = f.lines.iter().map(|l| l.edge).collect();
        assert_eq!(
            (edges[0], edges[2], edges[6], edges[3]),
            (Edge::Top, Edge::Head, Edge::Bottom, Edge::None)
        );
        assert!(
            f.lines[0].plain().starts_with(" ─"),
            "box drawing in the layout"
        );
    }

    #[test]
    fn br_breaks_lines_in_cells() {
        let f = layout("| A<br>bb | c |\n|---|---|\n| x<BR/>y | z |\n", 40);
        let text: Vec<String> = f.lines.iter().map(|l| l.plain()).collect();
        assert!(
            text[1].trim_start().starts_with("A ") && text[2].contains("bb"),
            "{text:?}"
        );
        assert_eq!(f.tables[0].text[1], ["x y", "z"], "copied as one line");
    }

    #[test]
    fn centred_tables_keep_clear_of_the_edges() {
        let src = "| a | b |\n|---|---|\n| one two three four five six | seven eight nine ten |\n";
        let f = Layouter {
            src,
            hooks: None,
            centre: true,
        }
        .layout(30);
        for l in &f.lines {
            let first = l.cells.iter().position(|c| c.s != " ").unwrap_or(0);
            assert!(first >= 1 && width(&l.cells) <= 29, "{:?}", l.plain());
        }
    }

    #[test]
    fn front_matter_is_yaml() {
        let src = "---\nname: mog\ndescription: one two three four five six seven\n---\n\n# Hi\n";
        let f = layout(src, 24);
        let text: Vec<String> = f.lines.iter().map(|l| l.plain()).collect();
        assert_eq!(text[0], "name: mog", "{text:?}");
        assert_eq!(text[1], "description: one two");
        assert!(text[2].starts_with("  three"), "{text:?}");
        assert!(f.lines[..4].iter().all(|l| l.fill), "shaded as code");
        assert!(!text.iter().any(|t| t.contains("---")));
        assert!(text.iter().any(|t| t == "Hi"), "the heading after it");
        for ln in &f.lines {
            assert!(width(&ln.cells) <= 24, "{:?}", ln.plain());
        }
    }

    #[test]
    fn width_never_exceeded() {
        let src = std::fs::read_to_string("sample.md").unwrap();
        for w in [30, 40, 80, 145] {
            for ln in layout(&src, w).lines {
                assert!(width(&ln.cells) <= w, "w={w}: {:?}", ln.plain());
            }
        }
    }

    #[test]
    fn blocks() {
        let got = dump(&layout(
            "Intro *it*\n\n- [x] done\n- [ ] todo\n\n3. three\n4. four\n\n> quote\n\n| a | b |\n|--:|---|\n| 1 | 2 |\n",
            40,
        ));
        let want = "Intro it\n\n● done\n○ todo\n\n3. three\n4. four\n\n│ quote\n\n ────┬────\n  a  │  b\n ━━━━┿━━━━\n  1  │  2\n ────┴────\n";
        assert_eq!(got, want);
    }

    #[test]
    fn task_states() {
        let got = dump(&layout(
            "- [/] half\n- [-] dropped\n- [?] ask\n- [!] urgent\n",
            40,
        ));
        assert_eq!(got, "◐ half\n– dropped\n? ask\n! urgent\n");
        let f = layout("- [-] dropped\n", 40);
        assert!(
            f.lines[0].cells[2..]
                .iter()
                .all(|c| c.st.strike && c.st.dim)
        );
    }

    #[test]
    fn source_view() {
        let src = "# Title\n\nSome *text*.\n\n- a\n- b\n";
        assert_eq!(block_starts(src), [0, 2, 4]);
        let f = source_frag(src, 40);
        assert_eq!(dump(&f), "# Title\n\nSome *text*.\n\n- a\n- b\n");
        assert_eq!(f.lines[4].src, 4);
        assert!(f.lines[0].cells.iter().all(|c| !c.st.code));
    }

    #[test]
    fn pictures_are_centred() {
        let img = Rc::new(Img {
            id: 1,
            sent: Default::default(),
            render: Box::new(|| image::RgbaImage::new(1, 1)),
        });
        let f = Frag::image(2, 10, img, "alt").centred(10, 31);
        assert_eq!(f.images[0].col, 10);
        assert_eq!(f.lines[0].plain(), format!("{}alt", " ".repeat(10)));
        let wide = Frag::image(1, 40, Rc::clone(&f.images[0].img), "").centred(40, 31);
        assert_eq!(
            wide.images[0].col, 0,
            "a picture wider than the pane starts at the edge"
        );
    }

    #[test]
    fn quotes_are_italic() {
        let f = Layouter {
            src: "> said `so`\n",
            hooks: None,
            centre: false,
        }
        .layout(40);
        let ln = &f.lines[0];
        assert_eq!(ln.plain(), "│ said so");
        assert!(!ln.cells[0].st.italic, "the bar is upright");
        assert!(ln.cells[2].st.italic);
        assert!(!ln.cells[7].st.italic, "code is upright");
    }

    #[test]
    fn wrapping() {
        let lines: Vec<String> = wrap(&cells("aaa bb cccccccc", &Style::default()), 5)
            .iter()
            .map(|l| l.iter().map(|c| c.s.as_str()).collect())
            .collect();
        assert_eq!(lines, ["aaa", "bb", "ccccc", "ccc"]);
    }

    #[test]
    fn tables_can_be_centred() {
        let f = Layouter {
            src: "| a | bb |\n|---|---|\n| 1 | 2 |\n",
            hooks: None,
            centre: true,
        }
        .layout(30);
        // 10 columns wide in 30: 10 spaces before it.
        assert_eq!(f.lines[0].plain(), format!("{}────┬─────", " ".repeat(10)));
        assert_eq!(f.tables[0].cols, [(10, 14), (15, 20)]);
        let wide = Layouter {
            src: "| a | bb |\n|---|---|\n| 1 | 2 |\n",
            hooks: None,
            centre: true,
        }
        .layout(8);
        assert!(wide.lines[0].plain().starts_with('─'), "too wide to centre");
    }

    #[test]
    fn tables_record_their_cells() {
        let f = layout("| a | bb |\n|---|---|\n| 1 | 2 |\n", 40);
        let t = &f.tables[0];
        assert_eq!(
            (t.line, t.lines, t.rows.clone()),
            (0, 5, vec![(1, 1), (3, 1)])
        );
        assert_eq!(t.cols, [(1, 5), (6, 11)], "a column clear on the left");
        assert_eq!(t.text, [["a", "bb"], ["1", "2"]]);
        assert_eq!(
            t.cell_at(2, 6),
            Some((0, 1)),
            "the header's rule is the header's"
        );
        assert_eq!(t.cell_at(4, 99), Some((1, 1)));
        assert_eq!(t.cell_at(5, 0), None);
        // In a list item, the indent moves the columns along.
        let f = layout("- item\n\n  | a | bb |\n  |---|---|\n  | 1 | 2 |\n", 40);
        let t = &f.tables[0];
        let x = f.lines[t.line + 1].plain().find('a').unwrap();
        assert_eq!(t.cell_at(t.line + 1, x), Some((0, 0)));
        assert_eq!(t.cols[0].0 + 1, x);
    }

    #[test]
    fn standalone_images() {
        struct Rec(Vec<String>);
        impl Hooks for Rec {
            fn heading(&mut self, _: &str, _: u8, _: usize) -> Option<Frag> {
                None
            }
            fn diagram(&mut self, _: &str, _: usize) -> Result<Frag, String> {
                Err(String::new())
            }
            fn picture(&mut self, dest: &str, _: &str, _: usize) -> Result<Frag, String> {
                self.0.push(dest.into());
                Ok(Frag {
                    lines: vec![Line::default(); 2],
                    ..Frag::default()
                })
            }
        }
        for (md, want) in [
            ("![a](x.png)", true),
            ("  ![a](x.png)  ", true),
            ("[![a](x.png)](https://e.x)", true),
            ("see ![a](x.png)", false),
            ("![a](x.png) ![b](y.png)", false),
            ("![a](x.png)\ntext", false),
        ] {
            let mut rec = Rec(vec![]);
            Layouter {
                src: md,
                hooks: Some(&mut rec),
                centre: false,
            }
            .layout(40);
            assert_eq!(rec.0.len() == 1, want, "{md:?}: {:?}", rec.0);
        }
    }

    #[test]
    fn paragraphs_of_pictures_are_rows() {
        // Pictures 1 row by 6 columns, but for "bad.png", which fails.
        struct Badges;
        impl Hooks for Badges {
            fn heading(&mut self, _: &str, _: u8, _: usize) -> Option<Frag> {
                None
            }
            fn diagram(&mut self, _: &str, _: usize) -> Result<Frag, String> {
                Err(String::new())
            }
            fn picture(&mut self, dest: &str, _: &str, _: usize) -> Result<Frag, String> {
                if dest == "bad.png" {
                    return Err("image bad.png: not found".into());
                }
                let img = Rc::new(Img {
                    id: dest.len() as u32,
                    sent: Default::default(),
                    render: Box::new(|| image::RgbaImage::new(1, 1)),
                });
                Ok(Frag::image(1, 6, img, ""))
            }
        }
        let lay = |md: &str, w: usize, centre: bool| {
            Layouter {
                src: md,
                hooks: Some(&mut Badges),
                centre,
            }
            .layout(w)
        };
        let md = "[![CI](a.png)](https://e.x) ![Release](bb.png)\n![bad](bad.png)\n";
        let f = lay(md, 40, false);
        let at: Vec<(usize, usize)> = f.images.iter().map(|p| (p.line, p.col)).collect();
        assert_eq!(at, [(0, 0), (0, 7)], "side by side, a column apart");
        assert!(
            f.lines[0].plain().ends_with("[image: bad]"),
            "{:?}",
            f.lines[0].plain()
        );
        // Too narrow for all: the next row, below the tallest.
        let f = lay(md, 14, false);
        let at: Vec<(usize, usize)> = f.images.iter().map(|p| (p.line, p.col)).collect();
        assert_eq!(at, [(0, 0), (0, 7)]);
        assert_eq!(f.lines[1].plain(), "[image: bad]");
        // Centred, as pictures are.
        let f = lay("![a](a.png) ![b](bb.png)\n", 40, true);
        assert_eq!(f.images[0].col, (40 - 13) / 2);
        // A picture with text beside it is not a row.
        let f = lay("![a](a.png) and text\n", 40, false);
        assert!(f.images.is_empty());
    }

    #[test]
    fn pictures_inside_text_are_a_line_high() {
        struct Tiny;
        impl Hooks for Tiny {
            fn heading(&mut self, _: &str, _: u8, _: usize) -> Option<Frag> {
                None
            }
            fn diagram(&mut self, _: &str, _: usize) -> Result<Frag, String> {
                Err(String::new())
            }
            fn picture(&mut self, _: &str, _: &str, _: usize) -> Result<Frag, String> {
                Err(String::new())
            }
            fn inline_picture(&mut self, dest: &str) -> Result<(u32, usize), String> {
                match dest {
                    "a.png" => Ok((9, 3)),
                    _ => Err("loading".into()),
                }
            }
        }
        let f = Layouter {
            src: "see ![tiny cat](a.png) here, not ![b](b.png)\n",
            hooks: Some(&mut Tiny),
            centre: false,
        }
        .layout(80);
        let pic = f.lines[0]
            .cells
            .iter()
            .find(|c| c.st.pic != 0)
            .expect("a picture");
        assert_eq!((pic.st.pic, pic.w, pic.s.as_str()), (9, 3, "tin"));
        assert!(pic.st.hidden, "its alt text is under it, not drawn");
        let text = f.lines[0].plain();
        assert!(text.starts_with("see tin here"), "{text}");
        assert!(text.ends_with("[image: b]"), "one still loading stays text");
        // Without pictures, as before.
        let f = layout("see ![tiny cat](a.png) here\n", 80);
        assert_eq!(f.lines[0].plain(), "see [image: tiny cat] here");
    }

    #[test]
    fn text_under_pictures() {
        let img = Rc::new(Img {
            id: 1,
            sent: Default::default(),
            render: Box::new(|| image::RgbaImage::new(1, 1)),
        });
        let f = Frag::image(2, 6, img, "graph LR\n  A[Start] --> B[Done]\n  B --> C\n");
        let rows: Vec<String> = f.lines.iter().map(Line::plain).collect();
        assert_eq!(rows, ["graph", "LR"], "wrapped to the picture's width");
        assert!(
            f.lines[1].searchable().contains("B[Done]"),
            "the rest is still searched"
        );
        assert!(f.lines.iter().all(|l| width(&l.cells) <= 6));
    }

    #[test]
    fn links() {
        assert_eq!(safe_url("HTTPS://x"), Some("HTTPS://x".into()));
        assert_eq!(safe_url("javascript:alert(1)"), None);
        let f = layout("[a](https://e.x) [b](javascript:x)", 40);
        let links: Vec<_> = f.lines[0]
            .cells
            .iter()
            .map(|c| c.st.link.as_deref().map(str::to_owned))
            .collect();
        assert_eq!(links, [Some("https://e.x".into()), None, None]);
    }
}
