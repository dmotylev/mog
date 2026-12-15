//! The interactive pager.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use base64::Engine;
use image::RgbaImage;
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM, SIGWINCH};

use crate::bandtext;
use crate::cursor;
use crate::images::{decode_image, image_key, local_image};
use crate::ipc::Open;
use crate::jobs::Jobs;
use crate::keys::{self, Act, Keys};
use crate::layout::{
    Cell, Frag, Hooks, Layouter, Line, Placed, Style, block_starts, cells, source_frag, width,
};
use crate::mermaid::{self, Theme};
use crate::notes::{self, Note};
use crate::raster::{Heads, Img, MERMAID_SCALE, Rgb, dark, fit, hex, scaled};
use crate::term::{Decoder, Event, Mouse, Tty, is_da1, parse_cell_size, parse_color};
use keybinds::{Key, KeyInput, Mods};

const COLOR_QUERY: &str = "\x1b]10;?\x1b\\\x1b]11;?\x1b\\\x1b[16t";
/// Asks whether kitty graphics work, with a 1x1 image that is never stored;
/// DA1 marks the end of the replies.
const PROBE: &str = "\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\\x1b[c";
const FIRST_ID: u32 = 0x2A0000;
/// How often the window size and the file are checked, in case a change
/// came without a signal.
const POLL: Duration = Duration::from_millis(500);
/// How often to ask for the colours again. Mode 2031 reports only switches
/// between dark and light, not a new theme of the same kind.
const COLOR_CHECK: Duration = Duration::from_secs(2);
/// How far borders go from the background towards the text colour, in
/// percent.
const LINE_MIX: u32 = 30;
/// Palette colour of inline code: yellow.
const INLINE_CODE: u8 = 3;
/// Clicks closer together than this count as one double or triple click.
const DOUBLE_CLICK: Duration = Duration::from_millis(400);

/// A table, by its index in the document, and a cell (row, column) of it.
type TableCell = (usize, (usize, usize));

/// What a mouse selection covers.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Picked {
    /// Text from one position to another, start first.
    Flow((usize, usize), (usize, usize)),
    /// Text inside one table cell (row, column).
    Cell {
        t: usize,
        cell: (usize, usize),
        s: (usize, usize),
        e: (usize, usize),
    },
    /// Whole cells of a table: rows and columns, inclusive.
    Cells {
        t: usize,
        rows: (usize, usize),
        cols: (usize, usize),
    },
}

/// One file's comments on their way: its index, label, source, the pane
/// that showed it, and the comments.
type Outgoing<'a> = (usize, String, &'a str, Option<&'a str>, &'a [Note]);

/// Rows above the first file in the file list.
const LIST_HEAD: usize = 2;

pub enum Msg {
    Input(Event),
    Signal(i32),
    /// A background job finished.
    Jobs,
    /// Another mog handed over a file to show or close, or asked for the
    /// files open; a close is answered `ok` if the file was open, and a
    /// list with the files, as JSON.
    Open(Open, Option<Sender<String>>),
    /// `mog --restart` asks this mog to start again as it is; answered
    /// `ok`, or why not.
    Restart(Sender<String>),
}

type Loader = Box<dyn Fn() -> Result<String, String>>;

/// What a laid-out page depends on besides its source: the pane's size,
/// cells and colours, the view, and how many background jobs had finished.
#[derive(Clone, PartialEq)]
struct Fit {
    cols: usize,
    cell: (usize, usize),
    colors: (Rgb, Rgb, bool, bool),
    pictures: bool,
    centre: bool,
    source: bool,
    changes: bool,
    jobs: u64,
}

/// Reads `path` for the pager, and the directory its images are relative
/// to. A temporary file of piped input is read once and deleted.
pub fn loader(path: &Path, delete: bool) -> Result<(Loader, PathBuf), String> {
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .to_path_buf();
    let show = path.display().to_string();
    if delete {
        let data = std::fs::read_to_string(path).map_err(|e| format!("{show}: {e}"));
        let _ = std::fs::remove_file(path);
        let data = data?;
        return Ok((Box::new(move || Ok(data.clone())), dir));
    }
    let path = path.to_path_buf();
    Ok((
        Box::new(move || std::fs::read_to_string(&path).map_err(|e| format!("{show}: {e}"))),
        dir,
    ))
}

/// An open file. The current file's document and view live in the pager
/// itself; its entry holds only its name, key and directory until another
/// file is shown and they swap.
struct Entry {
    name: String,
    /// The canonical path, to find a file that is opened again; none for
    /// piped input.
    key: Option<PathBuf>,
    dir: PathBuf,
    load: Loader,
    src: String,
    watch: Option<(PathBuf, Option<(u64, SystemTime)>)>,
    /// The view to return to: a block and a line within it.
    view: (usize, usize),
    /// The page as last laid out, and what it was laid out for; its
    /// pictures stay in the terminal while the file is open.
    laid: Option<(Frag, Fit)>,
    source: bool,
    query: String,
    hl: bool,
    /// Comments not yet sent, and the pane that showed the file.
    notes: Vec<Note>,
    from: Option<String>,
    /// The version last read, and where its changes start on `laid`.
    old: String,
    changes: Vec<usize>,
    /// The agent asked for a review, not done yet.
    review: bool,
}

impl Entry {
    fn new(name: String, key: Option<PathBuf>, dir: PathBuf) -> Entry {
        Entry {
            name,
            key,
            dir,
            load: Box::new(|| Ok(String::new())),
            src: String::new(),
            watch: None,
            view: (0, 0),
            laid: None,
            source: false,
            query: String::new(),
            hl: false,
            notes: Vec::new(),
            from: None,
            old: String::new(),
            changes: Vec::new(),
            review: false,
        }
    }
}

/// How a part of the status line looks.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Mark {
    Quiet,
    /// Something for the user to do.
    Act,
    /// The view's place in the page.
    Gauge,
}

/// A note's texts before its changes, and those undone, each with where
/// the cursor was.
type Undo = (Vec<(String, usize)>, Vec<(String, usize)>);

/// Annotations deleted together: each file's, by its path and name, with
/// where each one was in its list.
type Deleted = Vec<((Option<PathBuf>, String), Vec<(usize, Note)>)>;

/// An operator, d, c or y, waiting for what it acts on: where the cursor
/// was, and after i or a, whether a text object is inner.
#[derive(Clone, Copy, Debug)]
struct Op {
    act: Act,
    from: (usize, usize),
    object: Option<bool>,
}

/// A comment being written: which note, its text so far, and the cursor
/// as a char index.
struct Edit {
    note: usize,
    buf: String,
    at: usize,
}

/// Turns document parts into pictures and remembers what the terminal holds.
pub struct Gfx {
    pub heads: Rc<Heads>,
    pub jobs: Jobs,
    /// Resolves relative image paths.
    pub dir: PathBuf,
    pub theme: String,
    pub images: bool,
    /// Fetch pictures from https addresses.
    pub remote: bool,
    /// Centre pictures, diagrams and tables; `c` toggles it.
    pub centre: bool,

    cw: usize,
    ch: usize,
    reply_cell: Option<(usize, usize)>,
    fg: Rgb,
    bg: Rgb,
    fg_ok: bool,
    bg_ok: bool,
    kitty: bool,

    imgs: HashMap<String, Rc<Img>>,
    /// Where each picture inside text comes from, by its image's id, to
    /// draw it large when the mouse rests on it.
    inline_src: HashMap<u32, String>,
    next_id: u32,
}

impl Gfx {
    pub fn new(heads: Heads, jobs: Jobs, dir: PathBuf, theme: String, images: bool) -> Gfx {
        Gfx {
            heads: Rc::new(heads),
            jobs,
            dir,
            theme,
            images,
            remote: true,
            centre: true,
            cw: 0,
            ch: 0,
            reply_cell: None,
            fg: [0; 3],
            bg: [0; 3],
            fg_ok: false,
            bg_ok: false,
            kitty: false,
            imgs: HashMap::new(),
            inline_src: HashMap::new(),
            next_id: 0,
        }
    }

    fn on(&self) -> bool {
        self.kitty && self.images && self.cw > 0 && self.ch > 0 && self.bg_ok
    }

    fn image(&mut self, key: String, render: impl Fn() -> RgbaImage + 'static) -> Rc<Img> {
        if let Some(im) = self.imgs.get(&key) {
            return Rc::clone(im);
        }
        self.next_id += 1;
        let im = Rc::new(Img {
            id: FIRST_ID + self.next_id,
            sent: Default::default(),
            render: Box::new(render),
        });
        self.imgs.insert(key, Rc::clone(&im));
        im
    }

    /// A translucent pixel of the text colour, stretched over selected
    /// pictures.
    fn tint(&mut self) -> Rc<Img> {
        let fg = if self.fg_ok {
            self.fg
        } else if dark(self.bg) {
            [255; 3]
        } else {
            [0; 3]
        };
        self.image(format!("tint {}", hex(fg)), move || {
            RgbaImage::from_pixel(1, 1, image::Rgba([fg[0], fg[1], fg[2], 96]))
        })
    }

    fn mermaid_theme(&self) -> Theme {
        Theme {
            name: self.theme.clone(),
            fg: self.fg,
            bg: self.bg,
            fg_ok: self.fg_ok,
        }
    }

    /// Fits decoded pixels into the pane as one picture, centred if set.
    fn picture_frag(
        &mut self,
        key: &str,
        px: Arc<RgbaImage>,
        scale: f32,
        w: usize,
        text: &str,
        again: Option<crate::layout::Again>,
    ) -> Frag {
        let (cw, ch, bg) = (self.cw, self.ch, self.bg);
        let base = key.to_string();
        let (dw, dh, cols, rows) = fit(px.width(), px.height(), scale, w, cw, ch);
        let key = format!("{key}\n{w} {cw} {ch} {}", hex(bg));
        let full = Arc::clone(&px);
        let im = self.image(key, move || {
            scaled(&px, dw, dh, (cols * cw) as u32, (rows * ch) as u32)
        });
        let mut f = Frag::image(rows, cols, Rc::clone(&im), text);
        if let Some(p) = f.images.first_mut() {
            p.zoom = Some(Rc::new(crate::layout::Zoom {
                px: full,
                scale,
                key: base,
                again,
            }));
        }
        if self.centre { f.centred(cols, w) } else { f }
    }
}

impl Gfx {
    /// The pixels of the picture at `dest`, local or at an https address,
    /// decoded in the background: with the key they are cached by, or
    /// `None` while they load. `Err` holds why it cannot be drawn, empty
    /// for an address not fetched.
    fn pixels(&mut self, dest: &str) -> Result<Option<(String, crate::jobs::Pixels)>, String> {
        let (key, name, job): (String, String, Box<dyn FnOnce() -> _ + Send>) =
            match local_image(dest, &self.dir) {
                Some(path) => {
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let key = image_key(&path).map_err(|e| format!("image {name}: {e}"))?;
                    (
                        key,
                        format!("image {name}"),
                        Box::new(move || decode_image(&path)),
                    )
                }
                None if self.remote && crate::remote::is_remote(dest) => {
                    let url = dest.trim().to_string();
                    let host = url[8..]
                        .split(['/', '?', '#'])
                        .next()
                        .unwrap_or_default()
                        .to_string();
                    let key = format!("url {url}");
                    let job = move || crate::remote::fetch(&url).and_then(|p| decode_image(&p));
                    (key, format!("image from {host}"), Box::new(job))
                }
                None => return Err(String::new()),
            };
        match self.jobs.get(&key, job) {
            None => Ok(None),
            Some(Err(e)) => Err(format!("{name}: {e}")),
            Some(Ok(px)) => Ok(Some((key, px))),
        }
    }
}

impl Gfx {
    /// The picture inside text with image `id`, as large as it is, scaled
    /// down to fit `cols` by `rows`: its image and size in cells.
    fn popup(&mut self, id: u32, cols: usize, rows: usize) -> Option<(Rc<Img>, usize, usize)> {
        let dest = self.inline_src.get(&id)?.clone();
        let (key, px) = self.pixels(&dest).ok()??;
        let (cw, ch, bg) = (self.cw, self.ch, self.bg);
        let (mut dw, mut dh, _, r) = fit(px.width(), px.height(), 1.0, cols, cw, ch);
        if r > rows {
            let k = (rows * ch) as f64 / dh as f64;
            dw = ((dw as f64 * k) as u32).max(1);
            dh = ((dh as f64 * k) as u32).max(1);
        }
        let (c, r) = ((dw as usize).div_ceil(cw), (dh as usize).div_ceil(ch));
        let key = format!("{key}\npopup {dw}x{dh} {cw} {ch} {}", hex(bg));
        let im = self.image(key, move || {
            scaled(&px, dw, dh, (c * cw) as u32, (r * ch) as u32)
        });
        Some((im, c, r))
    }
}

/// The widest a picture inside text is drawn, in columns.
const MAX_INLINE_COLS: usize = 40;

impl Hooks for Gfx {
    fn heading(&mut self, text: &str, level: u8, w: usize) -> Option<Frag> {
        let (cw, ch, bg) = (self.cw, self.ch, self.bg);
        let fg = match (self.fg_ok, dark(bg)) {
            (true, _) => self.fg,
            (false, true) => [255; 3],
            (false, false) => [0; 3],
        };
        let plan = self.heads.plan(text, level, w, cw, ch)?;
        let key = format!("h{level} {w} {cw} {ch} {} {} {text}", hex(fg), hex(bg));
        let heads = Rc::clone(&self.heads);
        let p = plan.clone();
        let im = self.image(key, move || heads.draw(&p, cw, ch, fg));
        let mut f = Frag::default();
        for _ in 0..plan.rows {
            f.blank();
        }
        // Real text under the opaque image keeps the heading copyable.
        for (ln, row) in plan.lines.iter().zip(plan.line_rows(ch)) {
            f.lines[row].cells = cells(
                ln,
                &Style {
                    bold: true,
                    ..Style::default()
                },
            );
        }
        f.images.push(Placed {
            line: 0,
            col: 0,
            rows: f.lines.len(),
            cols: plan.cols,
            img: im,
            // Copying any part of a picture heading copies all of it.
            text: plan.lines.join(" "),
            zoom: None,
        });
        Some(f)
    }

    fn diagram(&mut self, src: &str, w: usize) -> Result<Frag, String> {
        let theme = self.mermaid_theme();
        let key = format!("m\n{}\n{src}", theme.key());
        let owned = src.to_string();
        let again: crate::layout::Again = {
            let (src, theme) = (src.to_string(), theme.clone());
            Arc::new(move |scale| mermaid::render_at(&src, &theme, scale))
        };
        match self.jobs.get(&key, move || mermaid::render(&owned, &theme)) {
            None => Err("rendering diagram…".into()),
            Some(Err(e)) => Err(format!("mermaid: {e}")),
            Some(Ok(px)) => Ok(self.picture_frag(&key, px, MERMAID_SCALE, w, src, Some(again))),
        }
    }

    fn picture(&mut self, dest: &str, alt: &str, w: usize) -> Result<Frag, String> {
        match self.pixels(dest)? {
            None => Err("loading image…".into()),
            Some((key, px)) => Ok(self.picture_frag(&key, px, 1.0, w, alt, None)),
        }
    }

    fn inline_picture(&mut self, dest: &str) -> Result<(u32, usize), String> {
        if !self.on() {
            return Err(String::new());
        }
        let (key, px) = self.pixels(dest)?.ok_or("loading")?;
        let (cw, ch, bg) = (self.cw, self.ch, self.bg);
        // As high as a line of text, as wide as that makes it.
        let dw = (px.width() as usize * ch)
            .div_ceil(px.height().max(1) as usize)
            .max(1);
        let cols = dw.div_ceil(cw).clamp(1, MAX_INLINE_COLS);
        let dw = dw.min(cols * cw);
        let key = format!("{key}\ninline {cw} {ch} {}", hex(bg));
        let im = self.image(key, move || {
            scaled(&px, dw as u32, ch as u32, (cols * cw) as u32, ch as u32)
        });
        self.inline_src.insert(im.id, dest.to_string());
        Ok((im.id, cols))
    }
}

pub struct Pager {
    tty: Option<Arc<Tty>>,
    load: Loader,
    src: String,
    gfx: Gfx,
    /// The file to reload when it changes, and its last seen state.
    watch: Option<(PathBuf, Option<(u64, SystemTime)>)>,

    rows: usize,
    cols: usize,
    doc: Frag,
    top: usize,
    /// Image ids with a placement on screen.
    placed: HashSet<u32>,

    query: String,
    typing: bool,
    /// The current search match: its line and starting column.
    matched: Option<(usize, usize)>,
    /// Highlight matches of the query, until Esc, as vim's hlsearch does.
    hl: bool,
    /// The scroll position last drawn.
    drawn_top: Option<usize>,
    /// Mouse selection in document (line, column) positions: where it
    /// started and where it is now.
    sel: Option<((usize, usize), (usize, usize))>,
    /// Visual mode: whether by whole lines, and where it started. The
    /// selection runs from there to the cursor.
    visual: Option<(bool, (usize, usize))>,
    /// An operator waiting for its motion, and the motion a key made.
    op: Option<Op>,
    last_motion: Option<Act>,
    /// What y, d and c last took, and whether as whole lines, for p.
    register: (String, bool),
    /// Each note's earlier and undone texts, with where the cursor was.
    undo: HashMap<usize, Undo>,
    /// Annotations deleted, for u, and those brought back, for ctrl-r.
    deleted: Vec<Deleted>,
    restored: Vec<Deleted>,
    dragging: bool,
    /// Table cells picked by a double or triple click.
    block: Option<Picked>,
    /// The last press on a table cell, and how many clicks it ended.
    clicks: Option<(Instant, TableCell, u8)>,
    /// Show the Markdown source instead of the rendered page.
    source: bool,
    /// Whether selection tints are placed over pictures.
    tinted: bool,
    message: String,
    /// The mog a restart runs: asked first whether it can take over.
    pub program: String,
    /// Whether `q` was just pressed with annotations not sent: once more
    /// quits. Taken by the next key.
    quit_asked: bool,
    /// `quit_asked` as it was before this key.
    quit_armed: bool,
    /// Whether the bottom line says how to see the keys: at the start,
    /// and after a key that does nothing, until the next key.
    hint: bool,
    help: bool,
    /// A diagram or picture shown on its own, filling the pane.
    viewer: Option<Viewer>,
    /// The viewer's zoom: the one it starts at, from the config, and the
    /// last one used, which the next picture opens at.
    pub view_start: f64,
    pub view_level: f64,
    /// When the viewer's zoom will have settled, to draw it sharp.
    viewer_due: Option<Instant>,
    count: Option<usize>,
    /// The cursor: line and column on the page, as vim's in normal mode,
    /// and the column it keeps to going up and down.
    caret: (usize, usize),
    want: usize,
    /// Keys typed toward a command not finished yet, shown as vim's
    /// showcmd does.
    pending: String,
    /// `f`, `F`, `t` or `T` waiting for its character: forward, and till.
    awaiting: Option<(bool, bool)>,
    /// How many characters r replaces with the next one typed.
    replacing: Option<usize>,
    /// The last of those, for `;` and `,`.
    last_find: Option<(char, bool, bool)>,
    /// The key tables, which also hold a key sequence in progress.
    pub keys: Keys,
    /// The page as laid out, before comment bands go in; `doc` has them.
    base: Frag,
    /// Comments on the shown file, not yet sent.
    notes: Vec<Note>,
    show_notes: bool,
    edit: Option<Edit>,
    /// Bands on the page: first line, lines, and which note.
    bands: Vec<(usize, usize, usize)>,
    /// For each of `bands`, which characters of the note each row shows.
    band_rows: Vec<Vec<notes::Row>>,
    /// Commented text on the page, first and last (line, column).
    noted: Vec<((usize, usize), (usize, usize))>,
    /// The comment each of `noted` belongs to.
    noted_by: Vec<usize>,
    /// The pane that showed the shown file, where comments go.
    pub from: Option<String>,
    /// Inside a bracketed paste.
    pasting: bool,
    /// How far the help screen is scrolled.
    help_top: usize,
    /// What the help screen is filtered by, and whether it is being typed.
    help_query: String,
    help_typing: bool,
    /// The version of the shown file last read, where the changes since
    /// start on `base`, and on `doc`.
    old: String,
    changes: Vec<usize>,
    change_at: Vec<usize>,
    show_changes: bool,
    /// Changed pictures and diagrams shown as they were.
    pics_before: bool,
    /// The picture inside text the mouse rests on: its line and column,
    /// and its image's id.
    hover: Option<(usize, usize, u32)>,
    /// How many times each picture inside text was placed last frame.
    inline_placed: HashMap<u32, u32>,
    /// The pictures the file shows, watched with it: when each changed.
    pic_stamps: Vec<(PathBuf, Option<(u64, SystemTime)>)>,
    /// Say how many changes there are after the next layout.
    announce: bool,
    /// Coming back after Rex restarts, when Rex offers it, and the options
    /// to come back with.
    pub resume: Option<crate::resume::Resume>,
    /// Quit to start again, as the resume ID given.
    pub restarting: Option<String>,
    /// The program file this mog was started as, to notice a new one.
    upgrade: Option<Upgrade>,
    pub args: Vec<String>,
    /// Ended by a signal, as when Rex closes the pane, not by the user.
    signalled: bool,
    /// The change last gone to, and the view it left: near the end of a
    /// page the view cannot reach the change, so this counts on from it.
    at_change: Option<(usize, usize)>,
    /// How marked text looks.
    pub styles: crate::styles::Styles,
    /// The marks of normal, insert and visual mode.
    pub marks: [String; 3],
    /// Open files in list order, and which one is shown.
    files: Vec<Entry>,
    cur: usize,
    /// The file shown before the current one, where the list opens.
    prev: usize,
    /// The file list, when shown, and its selected row.
    list: Option<usize>,
    /// Where the next relayout puts the view, instead of where it is now.
    restore: Option<(usize, usize)>,
    /// Background jobs finished so far, so a page laid out while one was
    /// still running is not reused.
    jobs_done: u64,
    /// Rename the Rex pane after the shown file.
    retitle: bool,
    /// Options for a mog that `o` opens in a pane of its own.
    pop_args: Vec<std::ffi::OsString>,
}

/// Leaves the alternate screen even if the pager panics.
struct Screen(Arc<Tty>);

impl Drop for Screen {
    fn drop(&mut self) {
        let _ = self.0.write(
            b"\x1b[0m\x1b[?2026l\x1b[0 q\x1b[?25h\x1b[<u\x1b[?2004l\x1b[?2031l\x1b[?1006l\x1b[?1003l\x1b[?1000l\x1b[?1049l",
        );
    }
}

#[derive(Default)]
struct Pending {
    redraw: bool,
    relayout: bool,
    resized: bool,
    quit: bool,
    settle: Option<Instant>,
    recheck: Option<Instant>,
}

impl Pager {
    /// A pager showing `src`, read by `load` from the file called `name`;
    /// `key` is its canonical path.
    pub fn new(name: String, key: Option<PathBuf>, load: Loader, src: String, gfx: Gfx) -> Pager {
        let old = crate::changes::baseline(key.as_deref(), &src);
        let first = Entry::new(name, key, gfx.dir.clone());
        Pager {
            tty: None,
            load,
            src,
            gfx,
            watch: None,
            rows: 0,
            cols: 0,
            doc: Frag::default(),
            top: 0,
            placed: HashSet::new(),
            query: String::new(),
            typing: false,
            matched: None,
            hl: false,
            drawn_top: None,
            sel: None,
            visual: None,
            op: None,
            last_motion: None,
            register: (String::new(), false),
            undo: HashMap::new(),
            deleted: Vec::new(),
            restored: Vec::new(),
            dragging: false,
            block: None,
            clicks: None,
            source: false,
            tinted: false,
            message: String::new(),
            program: String::new(),
            quit_asked: false,
            quit_armed: false,
            hint: true,
            help: false,
            viewer: None,
            view_start: 1.0,
            view_level: 1.0,
            viewer_due: None,
            count: None,
            caret: (0, 0),
            want: 0,
            pending: String::new(),
            awaiting: None,
            replacing: None,
            last_find: None,
            keys: Keys::default(),
            base: Frag::default(),
            notes: Vec::new(),
            show_notes: true,
            edit: None,
            bands: Vec::new(),
            band_rows: Vec::new(),
            noted: Vec::new(),
            noted_by: Vec::new(),
            from: None,
            pasting: false,
            help_top: 0,
            help_query: String::new(),
            help_typing: false,
            old,
            changes: Vec::new(),
            change_at: Vec::new(),
            show_changes: true,
            pics_before: false,
            pic_stamps: Vec::new(),
            inline_placed: HashMap::new(),
            hover: None,
            announce: true,
            at_change: None,
            resume: None,
            restarting: None,
            upgrade: None,
            args: Vec::new(),
            signalled: false,
            styles: Default::default(),
            marks: std::array::from_fn(|_| crate::config::MARK.into()),
            files: vec![first],
            cur: 0,
            prev: 0,
            list: None,
            restore: None,
            jobs_done: 0,
            retitle: false,
            pop_args: Vec::new(),
        }
    }

    /// Makes this the pane other mogs hand files to: it is named after the
    /// file shown, and `o` moves a file to a new pane opened with `args`.
    pub fn take_files(&mut self, args: Vec<std::ffi::OsString>) {
        self.retitle = true;
        self.pop_args = args;
    }

    /// Watches the program file `path` for a new mog, to start again as it
    /// if `auto`, else to say so.
    pub fn watch_program(&mut self, path: PathBuf, auto: bool) {
        let seen = program_stamp(&path);
        self.upgrade = Some(Upgrade {
            path,
            seen,
            settling: None,
            auto,
            ready: false,
            done: false,
        });
    }

    /// A new mog installed, settled and working: starts again as it, or
    /// says it is there. True to quit for the restart.
    fn upgraded(&mut self) -> bool {
        let Some(u) = &mut self.upgrade else {
            return false;
        };
        if !u.ready && !u.done {
            let now = program_stamp(&u.path);
            if now.is_none() || now == u.seen {
                u.settling = None;
                return false;
            }
            // Still being written: wait until it stays the same a while.
            match &u.settling {
                Some((s, at)) if *s == now && at.elapsed() >= UPGRADE_SETTLE => {}
                Some((s, _)) if *s == now => return false,
                _ => {
                    u.settling = Some((now, Instant::now()));
                    return false;
                }
            }
            u.seen = now;
            u.settling = None;
            // Off unless asked for: nothing new is run, only said.
            if !u.auto {
                u.done = true;
                self.message = "a new mog is installed: mog --restart starts it".into();
                return false;
            }
            // Only a newer release, signed with the maintainer's key, and
            // only what you or the system put there, as ssh asks of its keys.
            let checked = match &u.seen {
                Some((real, _)) => trusted(real).and_then(|()| {
                    let v = crate::signed::release(real, crate::signed::RELEASE_KEY)?;
                    let me = env!("CARGO_PKG_VERSION");
                    if crate::signed::newer(&v, me) {
                        Ok(())
                    } else {
                        Err(format!("it is mog {v}, not newer than {me}"))
                    }
                }),
                None => Err("it is gone".into()),
            };
            if let Err(why) = checked {
                u.done = true;
                self.message = format!("a new mog is installed, not restarted: {why}");
                return false;
            }
            // And it must run, or the restart would leave nothing.
            if std::process::Command::new(&u.path)
                .arg("--version")
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .ok()
                .is_none_or(|st| !st.success())
            {
                return false;
            }
            u.ready = true;
        }
        // Not while an annotation is being written: once it is done.
        if !u.ready || self.edit.is_some() {
            return false;
        }
        u.ready = false;
        u.done = true;
        self.restart().is_none()
    }

    /// Reloads the document whenever `path` changes.
    pub fn watch(&mut self, path: PathBuf) {
        let stamp = stamp(&path);
        self.watch = Some((path, stamp));
    }

    fn file_changed(&mut self) -> bool {
        // A picture it shows, replaced: its stamps are taken again on relayout.
        if self.pic_stamps.iter().any(|(p, last)| {
            let now = stamp(p);
            now.is_some() && now != *last
        }) {
            return true;
        }
        let Some((path, last)) = &mut self.watch else {
            return false;
        };
        let now = stamp(path);
        // A file being rewritten may be briefly missing; wait for it.
        if now.is_none() || now == *last {
            return false;
        }
        *last = now;
        true
    }

    fn reload(&mut self, b: &mut Vec<u8>) {
        match (self.load)() {
            Ok(src) => {
                self.announce = self.src != src;
                self.src = src;
                self.gfx.jobs.forget();
                self.relayout(b);
            }
            Err(e) => self.message = e,
        }
    }

    pub fn run(&mut self, tty: Tty, tx: Sender<Msg>, rx: Receiver<Msg>) -> Result<(), String> {
        let tty = Arc::new(tty);
        self.tty = Some(Arc::clone(&tty));
        // Register before entering the alternate screen so cleanup always runs.
        let mut signals = signal_hook::iterator::Signals::new([SIGWINCH, SIGTERM, SIGHUP, SIGINT])
            .map_err(|e| e.to_string())?;
        let signal_handle = signals.handle();
        let stx = tx.clone();
        thread::spawn(move || {
            for s in signals.forever() {
                if stx.send(Msg::Signal(s)).is_err() {
                    return;
                }
            }
        });

        // Mouse reporting: mog makes its own selection, which scrolls with
        // the text, instead of the terminal's, which stays on screen.
        // Kitty keyboard flag 1 tells Shift+Enter from Enter, and Esc from
        // the start of a sequence; terminals without it ignore the request.
        tty.write(
            b"\x1b[?1049h\x1b[?1000h\x1b[?1003h\x1b[?1006h\x1b[?2031h\x1b[?2004h\x1b[>1u\x1b[2J",
        )
        .map_err(|e| e.to_string())?;
        let screen = Screen(Arc::clone(&tty));

        let stop = Arc::new(AtomicBool::new(false));
        let reader = {
            let (tty, stop) = (Arc::clone(&tty), Arc::clone(&stop));
            thread::spawn(move || {
                let mut d = Decoder::default();
                let mut buf = [0u8; 4096];
                while !stop.load(Ordering::Relaxed) {
                    let Ok(n) = tty.read(&mut buf) else { return };
                    for ev in d.feed(&buf[..n]) {
                        if tx.send(Msg::Input(ev)).is_err() {
                            return;
                        }
                    }
                }
            })
        };

        if let Some(r) = &self.resume {
            let _ = tty.write(r.report().as_bytes());
        }
        let result = self.event_loop(&tty, &rx);
        // Quit by the user: not to be brought back. Closed by Rex, the
        // record is what brings it back.
        if !self.signalled
            && let Some(r) = &mut self.resume
        {
            let _ = tty.write(r.clear().as_bytes());
            r.forget();
        }

        // Stop reading before the terminal is restored.
        stop.store(true, Ordering::Relaxed);
        let _ = reader.join();
        signal_handle.close();
        let mut b = Vec::new();
        for im in self.gfx.imgs.values().filter(|im| im.sent.get()) {
            let _ = write!(b, "\x1b_Ga=d,d=I,q=2,i={}\x1b\\", im.id);
        }
        let _ = tty.write(&b);
        drop(screen);
        self.tty = None;
        result
    }

    fn event_loop(&mut self, tty: &Tty, rx: &Receiver<Msg>) -> Result<(), String> {
        tty.write(format!("{COLOR_QUERY}{PROBE}").as_bytes())
            .map_err(|e| e.to_string())?;
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut early = Vec::new();
        let mut opens = Vec::new();
        loop {
            match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(Msg::Input(Event::Reply(r))) if is_da1(&r) => break,
                Ok(Msg::Input(Event::Reply(r))) => self.reply(&r),
                Ok(Msg::Input(Event::Key(k))) => early.push(k),
                Ok(Msg::Open(o, answer)) => opens.push((o, answer)),
                Ok(Msg::Signal(s)) if s != SIGWINCH => {
                    self.signalled = true;
                    return Ok(());
                }
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => return Err("terminal closed".into()),
            }
        }

        self.measure();
        let mut b = Vec::new();
        self.relayout(&mut b);
        for (o, answer) in opens {
            if self.request(o, answer, &mut b) {
                return Ok(());
            }
        }
        for k in early {
            if self.key(k, &mut b) {
                return Ok(());
            }
        }
        let mut st = Pending {
            redraw: true,
            ..Pending::default()
        };
        let start = Instant::now();
        let mut poll = start + POLL;
        let mut colors = start + COLOR_CHECK;
        loop {
            if st.redraw {
                self.draw(&mut b);
                st.redraw = false;
            }
            if !b.is_empty() {
                tty.write(&b).map_err(|e| e.to_string())?;
                b.clear();
            }
            let next = [st.settle, st.recheck, Some(poll), self.viewer_due]
                .into_iter()
                .flatten()
                .min()
                .unwrap();
            match rx.recv_timeout(next.saturating_duration_since(Instant::now())) {
                Ok(m) => self.handle(m, &mut st, &mut b),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    self.signalled = true;
                    return Ok(());
                }
            }
            // Drain pending input first so held keys do not queue up frames.
            while let Ok(m) = rx.try_recv() {
                self.handle(m, &mut st, &mut b);
            }
            if st.quit {
                return Ok(());
            }
            self.persist();
            let now = Instant::now();
            if st.settle.is_some_and(|t| t <= now) {
                st.settle = None;
                st.recheck = Some(now + Duration::from_millis(250));
                // A tab created in the background may only now have real colours.
                b.extend_from_slice(COLOR_QUERY.as_bytes());
                st.resized |= self.measure();
            }
            if self.viewer_due.is_some_and(|t| t <= now) {
                st.redraw = true;
            }
            if st.recheck.is_some_and(|t| t <= now) {
                st.recheck = None;
                st.resized |= self.measure();
            }
            if poll <= now {
                poll = now + POLL;
                st.resized |= self.measure();
                // A pane that is not on screen yet does not report colours.
                if !self.gfx.bg_ok && now < start + Duration::from_secs(10) {
                    b.extend_from_slice(COLOR_QUERY.as_bytes());
                } else if colors <= now {
                    colors = now + COLOR_CHECK;
                    b.extend_from_slice(b"\x1b]10;?\x1b\\\x1b]11;?\x1b\\");
                }
                if self.file_changed() {
                    self.reload(&mut b);
                    st.redraw = true;
                }
                let said = self.message.len();
                if self.upgraded() {
                    return Ok(());
                }
                st.redraw |= self.message.len() != said;
            }
            if st.resized {
                // Colours may arrive only once a pane is shown.
                b.extend_from_slice(COLOR_QUERY.as_bytes());
                self.clear(&mut b);
            }
            if st.resized || st.relayout {
                self.relayout(&mut b);
                st.redraw = true;
            }
            st.resized = false;
            st.relayout = false;
        }
    }

    fn handle(&mut self, m: Msg, st: &mut Pending, b: &mut Vec<u8>) {
        match m {
            Msg::Input(Event::Key(k)) => {
                self.hover = None;
                st.quit |= self.key(k, b);
                st.redraw = true;
            }
            // Moving with no button: only a picture to show large, or to
            // stop showing, needs drawing.
            Msg::Input(Event::Mouse(m)) if m.button == 35 => {
                let was = self.hover;
                self.hover = self.picture_under(m);
                st.redraw |= self.hover != was;
            }
            Msg::Input(Event::Mouse(m)) => {
                self.hover = None;
                st.quit |= self.mouse(m, b);
                st.redraw = true;
            }
            // Mode 2031: the terminal switched between dark and light.
            Msg::Input(Event::Reply(r)) if r == "[200~" || r == "[201~" => {
                self.pasting = r == "[200~";
            }
            Msg::Input(Event::Reply(r)) if r.starts_with("[?997;") => {
                debug(&format!("colour scheme changed {r:?}"));
                b.extend_from_slice(COLOR_QUERY.as_bytes());
            }
            Msg::Input(Event::Reply(r)) => {
                let g = &self.gfx;
                let before = (g.fg, g.bg, g.fg_ok, g.bg_ok, g.reply_cell, g.kitty);
                self.reply(&r);
                let g = &self.gfx;
                if before != (g.fg, g.bg, g.fg_ok, g.bg_ok, g.reply_cell, g.kitty) {
                    self.measure();
                    st.relayout = true;
                }
            }
            Msg::Jobs => {
                self.jobs_done += 1;
                st.relayout = true;
            }
            Msg::Open(o, answer) => {
                st.quit |= self.request(o, answer, b);
                st.redraw = true;
            }
            Msg::Restart(answer) => {
                let why = self.restart();
                st.quit |= why.is_none();
                let _ = answer.send(why.unwrap_or_else(|| "ok".into()));
                st.redraw = true;
            }
            Msg::Signal(SIGWINCH) => st.settle = Some(Instant::now() + Duration::from_millis(70)),
            Msg::Signal(_) => {
                self.signalled = true;
                st.quit = true;
            }
        }
    }

    fn reply(&mut self, r: &str) {
        debug(&format!("reply {r:?}"));
        let g = &mut self.gfx;
        if let Some((which, c)) = parse_color(r) {
            if which == 10 {
                (g.fg, g.fg_ok) = (c, true);
            } else {
                (g.bg, g.bg_ok) = (c, true);
            }
        } else if let Some(cell) = parse_cell_size(r) {
            g.reply_cell = Some(cell);
        } else if r.starts_with("_G") && r.contains("i=31") {
            g.kitty = r.ends_with(";OK");
        }
    }

    /// Reads the window size and reports whether anything changed.
    fn measure(&mut self) -> bool {
        let Some(ws) = self.tty.as_ref().and_then(|t| t.size()) else {
            return false;
        };
        let (r, c) = (ws.ws_row as usize, ws.ws_col as usize);
        if r == 0 || c == 0 {
            return false;
        }
        let (mut w, mut h) = (ws.ws_xpixel as usize / c, ws.ws_ypixel as usize / r);
        if w == 0 || h == 0 {
            (w, h) = self.gfx.reply_cell.unwrap_or((0, 0));
        }
        let changed = (r, c, w, h) != (self.rows, self.cols, self.gfx.cw, self.gfx.ch);
        if changed {
            debug(&format!("measure {r}x{c} cells of {w}x{h} px"));
        }
        (self.rows, self.cols, self.gfx.cw, self.gfx.ch) = (r, c, w, h);
        changed
    }

    /// Rebuilds the document, keeping the same content at the top.
    fn relayout(&mut self, b: &mut Vec<u8>) {
        let (anchor, delta) = self.restore.take().unwrap_or_else(|| self.anchor());
        // The cursor stays where it was in the view.
        let cur = (self.caret.0.saturating_sub(self.top), self.caret.1);
        let centre = self.gfx.centre;
        let on = self.gfx.on();
        let hooks: Option<&mut dyn Hooks> = if on { Some(&mut self.gfx) } else { None };
        self.sel = None; // positions refer to the old layout
        self.visual = None;
        self.block = None;
        self.dragging = false;
        let w = self.cols.max(1);
        self.base = if self.source {
            source_frag(&self.src, w)
        } else {
            Layouter {
                src: &self.src,
                hooks,
                centre,
            }
            .layout(w)
        };
        self.changes.clear();
        self.pic_stamps = self.files[self.cur]
            .key
            .as_deref()
            .filter(|_| self.watch.is_some())
            .map(|k| crate::changes::picture_files(k, &self.src))
            .unwrap_or_default()
            .into_iter()
            .map(|p| {
                let s = stamp(&p);
                (p, s)
            })
            .collect();
        // The version last read, its changed pictures as they were.
        let read = self.files[self.cur].key.as_deref().map_or_else(
            || self.old.clone(),
            |k| crate::changes::as_read(k, &self.old),
        );
        if self.show_changes && read != self.src {
            use crate::changes::{blocks, mark, source_lines};
            let (old, units, old_units) = if self.source {
                (
                    source_frag(&read, w),
                    source_lines(&self.src),
                    source_lines(&read),
                )
            } else {
                let old = Layouter {
                    src: &read,
                    hooks: None,
                    centre,
                }
                .layout(w);
                (old, blocks(&self.src), blocks(&read))
            };
            let lay = |s: &str| {
                Layouter {
                    src: s,
                    hooks: None,
                    centre,
                }
                .layout(w)
            };
            let key = self.key_for(Act::Flip);
            let gfx = &mut self.gfx;
            let mut draw = |s: &str| {
                let hooks: Option<&mut dyn Hooks> = if on { Some(&mut *gfx) } else { None };
                Layouter {
                    src: s,
                    hooks,
                    centre,
                }
                .layout(w)
            };
            let pics = (!self.source).then_some(crate::changes::Pics {
                before: self.pics_before,
                key,
                lay: &mut draw,
            });
            self.changes = mark(
                &mut self.base,
                &units,
                &old,
                &old_units,
                w,
                !self.source,
                &lay,
                pics,
            );
        }
        if std::mem::take(&mut self.announce) {
            self.say_changes();
        }
        self.apply_notes();
        self.matched = None;
        self.top = self.place((anchor, delta));
        self.clamp();
        self.caret = (self.top + cur.0, cur.1);
        self.keep_in_view();
        self.prune(b);
    }

    /// Deletes pictures no open file uses from the terminal.
    fn prune(&mut self, b: &mut Vec<u8>) {
        // Pictures of other open files stay, to show them again quickly.
        let used: HashSet<u32> = self
            .doc
            .images
            .iter()
            .chain(
                self.files
                    .iter()
                    .flat_map(|e| &e.laid)
                    .flat_map(|l| &l.0.images),
            )
            .map(|p| p.img.id)
            .chain(
                std::iter::once(&self.doc)
                    .chain(self.files.iter().flat_map(|e| &e.laid).map(|l| &l.0))
                    .flat_map(|f| &f.lines)
                    .flat_map(|l| &l.cells)
                    .map(|c| c.st.pic)
                    .filter(|&id| id != 0),
            )
            .collect();
        let many = self.gfx.imgs.len() > 128;
        self.gfx.imgs.retain(|_, im| {
            if used.contains(&im.id) {
                return true;
            }
            if im.sent.get() {
                let _ = write!(b, "\x1b_Ga=d,d=I,q=2,i={}\x1b\\", im.id);
                im.sent.set(false);
                self.placed.remove(&im.id);
            }
            !many
        });
    }

    /// The line of the page at `anchor`, as `anchor()` gave it.
    fn place(&self, (src, delta): (usize, usize)) -> usize {
        let Some(i) = self.doc.lines.iter().position(|l| l.src == src) else {
            return 0;
        };
        let same = self.doc.lines[i..]
            .iter()
            .take_while(|l| l.src == src)
            .count();
        i + delta.min(same.saturating_sub(1))
    }

    /// The view's place that survives a relayout: the block at the top and
    /// how many of its lines are above the view.
    fn anchor(&self) -> (usize, usize) {
        let Some(ln) = self.doc.lines.get(self.top) else {
            return (0, 0);
        };
        let delta = self.doc.lines[..self.top]
            .iter()
            .rev()
            .take_while(|l| l.src == ln.src)
            .count();
        (ln.src, delta)
    }

    /// Moves the current file's document into its entry.
    fn stash(&mut self) {
        let view = self.anchor();
        let fit = self.fit();
        let doc = std::mem::take(&mut self.base);
        self.doc = Frag::default();
        self.edit = None;
        let e = &mut self.files[self.cur];
        e.laid = Some((doc, fit));
        std::mem::swap(&mut e.notes, &mut self.notes);
        std::mem::swap(&mut e.from, &mut self.from);
        std::mem::swap(&mut e.old, &mut self.old);
        e.changes = std::mem::take(&mut self.changes);
        std::mem::swap(&mut e.load, &mut self.load);
        std::mem::swap(&mut e.src, &mut self.src);
        std::mem::swap(&mut e.watch, &mut self.watch);
        e.view = view;
        e.source = self.source;
        e.query = std::mem::take(&mut self.query);
        e.hl = self.hl;
    }

    /// Shows file `i` where the pager left it, after `stash` or after the
    /// current file was closed.
    fn show(&mut self, i: usize, b: &mut Vec<u8>) {
        self.cur = i;
        let e = &mut self.files[i];
        std::mem::swap(&mut e.load, &mut self.load);
        std::mem::swap(&mut e.src, &mut self.src);
        std::mem::swap(&mut e.watch, &mut self.watch);
        self.source = e.source;
        std::mem::swap(&mut e.notes, &mut self.notes);
        std::mem::swap(&mut e.from, &mut self.from);
        std::mem::swap(&mut e.old, &mut self.old);
        let changes = std::mem::take(&mut e.changes);
        self.query = std::mem::take(&mut e.query);
        self.hl = e.hl;
        self.gfx.dir = e.dir.clone();
        let view = e.view;
        let laid = e.laid.take();
        self.title();
        // Only the shown file is watched; read it again in case it changed.
        let mut same = true;
        if let Ok(src) = (self.load)() {
            same = src == self.src;
            self.src = src;
        }
        if let Some((path, last)) = &mut self.watch {
            *last = stamp(path);
        }
        self.typing = false;
        self.matched = None;
        self.sel = None;
        self.block = None;
        self.drawn_top = None;
        self.blank(b);
        match laid.filter(|(_, fit)| same && *fit == self.fit()) {
            // Unchanged: keep the page, and the pictures already sent.
            Some((doc, _)) => {
                self.base = doc;
                self.changes = changes;
                self.say_changes();
                self.apply_notes();
                self.top = self.place(view);
                self.clamp();
            }
            None => {
                self.restore = Some(view);
                self.announce = true;
                self.relayout(b);
            }
        }
    }

    fn fit(&self) -> Fit {
        let g = &self.gfx;
        Fit {
            cols: self.cols,
            cell: (g.cw, g.ch),
            colors: (g.fg, g.bg, g.fg_ok, g.bg_ok),
            pictures: g.on(),
            centre: g.centre,
            source: self.source,
            changes: self.show_changes,
            jobs: self.jobs_done,
        }
    }

    /// Renames the Rex pane after the shown file, without waiting for rex.
    fn title(&self) {
        if !self.retitle {
            return;
        }
        let label = format!("mog {}", self.files[self.cur].name);
        thread::spawn(move || {
            let _ = std::process::Command::new("rex")
                .args(["block", "rename", "--", &label])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        });
    }

    fn switch(&mut self, i: usize, b: &mut Vec<u8>) {
        if i != self.cur {
            self.prev = self.cur;
            self.stash();
            self.show(i, b);
        }
    }

    /// Closes file `i` and reports whether it was the last one. Closing the
    /// shown file shows the next one, or the one before if it was last.
    fn close(&mut self, i: usize, b: &mut Vec<u8>) -> bool {
        if self.files.len() == 1 {
            return true;
        }
        self.files.remove(i);
        let fix = |x: usize| if x > i { x - 1 } else { x };
        if i == self.cur {
            if self.prev != i {
                self.prev = fix(self.prev);
            }
            self.show(i.min(self.files.len() - 1), b);
        } else {
            self.cur = fix(self.cur);
            self.prev = if self.prev == i {
                self.cur
            } else {
                fix(self.prev)
            };
        }
        self.prune(b);
        false
    }

    /// Handles a request from another mog and reports whether to quit.
    fn request(&mut self, o: Open, answer: Option<Sender<String>>, b: &mut Vec<u8>) -> bool {
        if o.list {
            if let Some(a) = answer {
                let _ = a.send(serde_json::to_string(&self.listing()).unwrap_or_default());
            }
            return false;
        }
        if !o.close {
            self.open(o, b);
            return false;
        }
        let found = self.find(&o.path);
        if let Some(a) = answer {
            let _ = a.send(if found.is_some() { "ok" } else { "no" }.into());
        }
        found.is_some_and(|i| self.close(i, b))
    }

    /// Moves file `i` to a new pane of its own and reports whether that
    /// left nothing to show.
    fn pop(&mut self, i: usize, b: &mut Vec<u8>) -> bool {
        if !self.retitle {
            self.message = "o works in a pane opened with mog --pane".into();
            return false;
        }
        let exe = match std::env::current_exe() {
            Ok(e) => e,
            Err(e) => {
                self.message = e.to_string();
                return false;
            }
        };
        let mut cmd = std::process::Command::new(exe);
        cmd.args(["--pane", "--new"]).args(&self.pop_args);
        let piped = match &self.files[i].key {
            Some(path) => {
                cmd.arg("--").arg(path);
                None
            }
            // Piped input has no file; hand over the text itself.
            None => {
                cmd.arg("-").stdin(std::process::Stdio::piped());
                Some(if i == self.cur {
                    self.src.clone()
                } else {
                    self.files[i].src.clone()
                })
            }
        };
        let run = cmd
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .and_then(|mut child| {
                if let (Some(text), Some(mut stdin)) = (piped, child.stdin.take()) {
                    stdin.write_all(text.as_bytes())?;
                }
                child.wait_with_output()
            });
        match run {
            Ok(out) if out.status.success() => self.close(i, b),
            Ok(out) => {
                let err = String::from_utf8_lossy(&out.stderr);
                self.message = err.lines().next().unwrap_or("could not open a pane").into();
                false
            }
            Err(e) => {
                self.message = e.to_string();
                false
            }
        }
    }

    /// The open file at `path`.
    fn find(&self, path: &Path) -> Option<usize> {
        let key = std::fs::canonicalize(path).unwrap_or(path.to_path_buf());
        self.files.iter().position(|e| e.key.as_ref() == Some(&key))
    }

    /// Shows a file handed over by another mog, adding it to the list
    /// unless it is there already.
    fn open(&mut self, o: Open, b: &mut Vec<u8>) {
        let key = (!o.delete).then(|| std::fs::canonicalize(&o.path).unwrap_or(o.path.clone()));
        if let Some(i) = (!o.delete).then(|| self.find(&o.path)).flatten() {
            if i == self.cur {
                self.reload(b);
            } else {
                self.switch(i, b);
            }
            if o.from.is_some() {
                self.from = o.from;
            }
            self.files[i].review |= o.review;
            return;
        }
        let (load, dir) = match loader(&o.path, o.delete) {
            Ok(l) => l,
            Err(e) => return self.message = e,
        };
        let src = match load() {
            Ok(s) => s,
            Err(e) => return self.message = e,
        };
        let mut e = Entry::new(o.name, key, dir);
        e.old = crate::changes::baseline(e.key.as_deref(), &src);
        e.from = o.from;
        e.review = o.review;
        e.load = load;
        e.src = src;
        if !o.delete {
            e.watch = Some((o.path.clone(), stamp(&o.path)));
        }
        self.prev = self.cur;
        self.stash();
        self.files.push(e);
        self.list = None;
        self.help = false;
        self.show(self.files.len() - 1, b);
    }

    /// The bottom line, with the mode, always shows.
    fn bottom_line(&self) -> bool {
        true
    }

    /// The open files, for `mog --list`.
    fn listing(&self) -> Vec<crate::ipc::Listed> {
        (self.files.iter().enumerate())
            .map(|(i, e)| crate::ipc::Listed {
                path: e
                    .key
                    .as_ref()
                    .map_or(e.name.clone(), |p| p.display().to_string()),
                shown: i == self.cur,
                annotations: if i == self.cur {
                    self.notes.len()
                } else {
                    e.notes.len()
                },
                review: e.review,
                changed: self.unread(i),
            })
            .collect()
    }

    /// Marks the file shown as waiting for the user's review.
    pub fn ask_review(&mut self) {
        if let Some(e) = self.files.get_mut(self.cur) {
            e.review = true;
        }
    }

    /// The right of the bottom line, each part when there is something to
    /// say: from all files to this one, how many are open and how many of
    /// them wait for review, the comments here and in all, whether this
    /// file waits for review, and where the view is in the page.
    fn status(&self) -> Vec<(String, Mark)> {
        let n = self.files.len();
        let mut out = Vec::new();
        if n > 1 {
            out.push((format!("{n} files"), Mark::Quiet));
        }
        let waiting = self.files.iter().filter(|e| e.review).count();
        // With one file open, "needs review" says it all.
        if waiting > 0 && n > 1 {
            out.push((format!("{waiting} to review"), Mark::Quiet));
        }
        let here = self.notes.len();
        let all = here
            + (self.files.iter().enumerate())
                .filter(|&(i, _)| i != self.cur)
                .map(|(_, e)| e.notes.len())
                .sum::<usize>();
        if all > 0 {
            out.push((format!("{here}/{all} annotations"), Mark::Quiet));
        }
        if self.files.get(self.cur).is_some_and(|e| e.review) {
            out.push(("needs review".to_string(), Mark::Act));
        }
        if let Some(g) = self.gauge() {
            out.push((g, Mark::Gauge));
        }
        out
    }

    /// Where the view is in the page, as ten cells: ━ for what is on
    /// screen, ─ for what is above and below. None if it all fits.
    fn gauge(&self) -> Option<String> {
        // The page without the bottom line, which this decides on.
        let body = self.rows.saturating_sub(1).max(1);
        gauge(self.top, body, self.doc.lines.len())
    }

    /// Every match in document order, as (line, column).
    fn all_matches(&self) -> Vec<(usize, usize)> {
        (0..self.doc.lines.len())
            .flat_map(|i| self.match_cols(i).into_iter().map(move |c| (i, c)))
            .collect()
    }

    /// Search status for the bottom line, as in `"word" 12/30 (in image)`.
    fn search_status(&self) -> String {
        let all = self.all_matches();
        let at = self.matched.and_then(|m| all.iter().position(|&x| x == m));
        let mut s = match at {
            Some(k) => format!("\"{}\" {}/{}", self.query, k + 1, all.len()),
            None => format!("\"{}\" {} matches", self.query, all.len()),
        };
        if self.matched.is_some_and(|(i, _)| self.in_picture(i)) {
            s.push_str(" (in image)");
        }
        s
    }

    /// Moves the cursor to `at` and the view after it.
    fn go(&mut self, at: (usize, usize)) {
        let line = at.0.min(self.doc.lines.len().saturating_sub(1));
        self.caret = (line, cursor::snap(&self.doc, line, at.1));
        self.want = self.caret.1;
        self.follow();
    }

    /// `n` lines down, or up, keeping to the column the cursor wants.
    fn move_lines(&mut self, n: isize) {
        let skip = |i: usize| self.no_rest(i);
        self.caret = cursor::lines(&self.doc, self.caret.0, n, self.want, &skip);
        self.follow();
    }

    /// Scrolls the view and the cursor together, as vim's ctrl-d and
    /// ctrl-f do; at the page's ends, the cursor goes on alone.
    fn drag(&mut self, by: isize) {
        self.scroll(by);
        let skip = |i: usize| self.no_rest(i);
        self.caret = cursor::lines(&self.doc, self.caret.0, by, self.want, &skip);
        self.keep_in_view();
    }

    /// `f`, `F`, `t` or `T` for `c`, `n` times; it stays if there is none.
    fn find_char(&mut self, c: char, fwd: bool, till: bool, n: usize) {
        let mut at = self.caret;
        for k in 0..n {
            // A repeated t looks past the character it stopped before.
            let from = if till && k > 0 {
                (at.0, cursor::step(&self.doc, at, if fwd { 1 } else { -1 }))
            } else {
                at
            };
            match cursor::find(&self.doc, from, c, fwd, till) {
                Some(col) => at = (at.0, col),
                None => break,
            }
        }
        self.go(at);
    }

    /// Lines of margin the cursor keeps from the view's top and bottom, as
    /// vim's scrolloff.
    fn margin(&self) -> usize {
        2.min(self.body().saturating_sub(1) / 2)
    }

    /// Scrolls so the cursor is in view, with the margin.
    fn follow(&mut self) {
        let (body, off, l) = (self.body(), self.margin(), self.caret.0);
        if l < self.top + off {
            self.top = l.saturating_sub(off);
        } else if l + off >= self.top + body {
            self.top = l + off + 1 - body;
        }
        self.clamp();
        // Under a pinned header counts as out of view.
        if let Some((_, n)) = self.pinned()
            && l < self.top + n
        {
            self.top = l.saturating_sub(n + off);
            self.clamp();
        }
    }

    /// Brings the cursor into the view, as vim does when the view moves
    /// without it: to the nearest line in view that can hold it.
    fn keep_in_view(&mut self) {
        let len = self.doc.lines.len();
        if len == 0 {
            self.caret = (0, 0);
            return;
        }
        let (body, off) = (self.body(), self.margin());
        let pin = self.pinned().map_or(0, |p| p.1);
        let lo = (self.top + pin + if self.top > 0 { off } else { 0 }).min(len - 1);
        let end = (self.top + body).min(len);
        let more = self.top + body < len;
        let hi = end
            .saturating_sub(1 + if more { off } else { 0 })
            .clamp(lo, len - 1);
        let mut l = self.caret.0.clamp(lo, hi);
        if self.in_picture(l) {
            let down = (l..=hi).find(|&k| !self.in_picture(k));
            let up = (lo..l).rev().find(|&k| !self.in_picture(k));
            l = match (up, down) {
                (Some(u), Some(d)) if l - u < d - l => u,
                (_, Some(d)) => d,
                (Some(u), None) => u,
                (None, None) => l,
            };
        }
        let col = if l == self.caret.0 {
            self.caret.1
        } else {
            self.want
        };
        self.caret = (l, cursor::snap(&self.doc, l, col));
    }

    /// The screen row line `i` is on, if it is on screen.
    fn row_of(&self, i: usize) -> Option<usize> {
        (0..self.body()).find(|&y| self.line_at(y) == i)
    }

    /// The mode, as vim names it, for the bottom line: 1 normal, 2 insert,
    /// 3 visual, 4 command.
    fn mode(&self) -> u8 {
        if self.typing {
            4
        } else if self.edit.is_some() {
            2
        } else if self.visual.is_some() {
            3
        } else {
            1
        }
    }

    /// The selection, in visual mode, from where it started to the cursor.
    fn sync_visual(&mut self) {
        let Some((lines, a)) = self.visual else {
            return;
        };
        let c = self.caret;
        self.sel = Some(if lines {
            let (s, e) = (a.0.min(c.0), a.0.max(c.0));
            ((s, 0), (e, usize::MAX))
        } else {
            (a, c)
        });
    }

    /// Starts visual mode, by characters or by `lines`; the same again
    /// leaves it, and the other switches to it.
    fn visual(&mut self, lines: bool) {
        self.block = None;
        self.visual = match self.visual {
            Some((l, _)) if l == lines => {
                self.sel = None;
                None
            }
            Some((_, a)) => Some((lines, a)),
            None => Some((lines, self.caret)),
        };
        self.sync_visual();
    }

    /// `gn`: selects the search match under the cursor, or the next one.
    fn select_match(&mut self) {
        if self.query.is_empty() {
            self.message = format!("search with {} first", self.key_for(Act::Find));
            return;
        }
        let (i, col) = self.caret;
        let here = self
            .match_spans(i)
            .into_iter()
            .find(|&(s, e)| s <= col && col <= e);
        let (s, e) = match here {
            Some(span) => {
                self.matched = Some((i, span.0));
                self.hl = true;
                span
            }
            None => {
                self.matched = None;
                self.search(1);
                let Some((i, c)) = self.matched else { return };
                let span = self
                    .match_spans(i)
                    .into_iter()
                    .find(|&(s, _)| s == c)
                    .unwrap_or((c, c));
                (span.0, span.1)
            }
        };
        let i = self.matched.map_or(i, |m| m.0);
        self.visual = Some((false, (i, s)));
        self.caret = (i, e);
        self.want = e;
        self.sync_visual();
    }

    /// The search matches on line `i`: first and last columns of each.
    fn match_spans(&self, i: usize) -> Vec<(usize, usize)> {
        let ln = &self.doc.lines[i];
        occurrences(ln, &self.query)
            .into_iter()
            .map(|(s, e)| (column(ln, s), column(ln, e)))
            .collect()
    }

    fn body(&self) -> usize {
        self.rows
            .saturating_sub(usize::from(self.bottom_line()))
            .max(1)
    }

    fn clamp(&mut self) {
        self.top = self
            .top
            .min(self.doc.lines.len().saturating_sub(self.body()));
    }

    fn scroll(&mut self, by: isize) {
        self.top = self.top.saturating_add_signed(by);
        self.clamp();
    }

    /// A long table's header, kept at the top of the view while its rows
    /// scroll under it: its first line and how many, the rule under it
    /// included. Only while the header is partly gone and rows still show
    /// below it.
    fn pinned(&self) -> Option<(usize, usize)> {
        let t = self
            .doc
            .tables
            .iter()
            .find(|t| (t.line..t.line + t.lines).contains(&self.top))?;
        let &(r, h) = t.rows.first()?;
        let (first, n) = (t.line + r, h + 1);
        // The last row's last line, above the bottom rule.
        let last = t.line + t.lines.checked_sub(2)?;
        (self.top > first && last >= self.top + n && n < self.body()).then_some((first, n))
    }

    /// The document line on screen row `y`.
    fn line_at(&self, y: usize) -> usize {
        match self.pinned() {
            Some((first, n)) if y < n => first + y,
            _ => self.top + y,
        }
    }

    /// The picture inside text under the mouse, if any.
    fn picture_under(&self, m: Mouse) -> Option<(usize, usize, u32)> {
        if self.help || self.list.is_some() || self.edit.is_some() || m.row >= self.body() {
            return None;
        }
        self.inline_on_screen()
            .into_iter()
            .find(|&(y, x, _, cols)| y == m.row && (x..x + cols).contains(&m.col))
            .map(|(y, x, id, _)| (self.line_at(y), x, id))
    }

    /// The pictures inside text on screen: row, column, image id, and the
    /// columns of it shown.
    fn inline_on_screen(&self) -> Vec<(usize, usize, u32, usize)> {
        let mut out = Vec::new();
        for y in 0..self.body() {
            let i = self.line_at(y);
            let Some(l) = self.doc.lines.get(i).filter(|_| !self.in_picture(i)) else {
                continue;
            };
            let mut x = 0;
            for c in &l.cells {
                if c.st.pic != 0 && x < self.cols {
                    out.push((y, x, c.st.pic, c.w.min(self.cols - x)));
                }
                x += c.w;
            }
        }
        out
    }

    fn visible(&self, p: &Placed) -> bool {
        p.line < self.top + self.body() && p.line + p.rows > self.top
    }

    fn draw(&mut self, b: &mut Vec<u8>) {
        if self.help {
            return self.draw_help(b);
        }
        if self.viewer.is_some() {
            return self.draw_viewer(b);
        }
        if let Some(sel) = self.list {
            return self.draw_list(b, sel);
        }
        // Upload before starting the synchronized frame, so it stays short.
        for p in &self.doc.images {
            if self.visible(p) && !p.img.sent.get() {
                p.img.transmit(b);
            }
        }
        let inline = self.inline_on_screen();
        let by_id: HashMap<u32, Rc<Img>> = if inline.is_empty() {
            HashMap::new()
        } else {
            self.gfx
                .imgs
                .values()
                .map(|im| (im.id, Rc::clone(im)))
                .collect()
        };
        for (_, _, id, _) in &inline {
            if let Some(im) = by_id.get(id).filter(|im| !im.sent.get()) {
                im.transmit(b);
            }
        }
        self.keep_in_view();
        b.extend_from_slice(b"\x1b[?2026h\x1b[?25l");
        if let Some(prev) = self.drawn_top.filter(|&p| p != self.top) {
            // Scroll the screen itself, not only its contents, so the
            // terminal can move or drop its own text selection with the text.
            let n = prev.abs_diff(self.top).min(self.rows);
            let dir = if self.top > prev { 'S' } else { 'T' };
            let _ = write!(b, "\x1b[{n}{dir}");
        }
        self.drawn_top = Some(self.top);
        for y in 0..self.rows {
            let _ = write!(b, "\x1b[{};1H\x1b[0m\x1b[K", y + 1);
            let i = self.line_at(y);
            if y >= self.body() || i >= self.doc.lines.len() {
                continue;
            }
            let line = &self.doc.lines[i];
            let mut shown = Cow::Borrowed(line);
            // Over shaded table rows, the header's rules are shaded with it
            // and the last one goes to the edge of its row.
            if self.gfx.fg_ok
                && self.gfx.bg_ok
                && let Some((glyph, shade)) = line.edge.shaded()
            {
                let mut ln = line.clone();
                for c in ln.cells.iter_mut().filter(|c| c.st.line) {
                    if let Some(g) = glyph {
                        c.s = g.into();
                    }
                    c.st.shade = shade;
                }
                shown = Cow::Owned(ln);
            }
            if self.in_picture(i) {
                // Pictures are transparent, so the text under them is hidden;
                // the selection tint and the search status stand in for it.
                let mut l = line.clone();
                for c in &mut l.cells {
                    c.st.hidden = true;
                }
                self.write_line(b, &l, self.cols);
                continue;
            }
            if self.hl {
                let current = self.matched.filter(|m| m.0 == i).map(|m| m.1);
                shown = Cow::Owned(highlight(&shown, &self.query, current));
            }
            let editing = self.edit.as_ref().map(|e| e.note);
            for (&(s, e), &k) in self.noted.iter().zip(&self.noted_by) {
                if (s.0..=e.0).contains(&i) {
                    let from = if i == s.0 { s.1 } else { 0 };
                    let to = if i == e.0 { e.1 } else { usize::MAX };
                    shown = Cow::Owned(tint(&shown, from, to, editing == Some(k)));
                }
            }
            if let Some((from, to)) = self.selected_cols(i) {
                shown = Cow::Owned(select(&shown, from, to));
            }
            self.write_line(b, &shown, self.cols);
        }
        let (cw, ch) = (self.gfx.cw, self.gfx.ch);
        let mut now = HashSet::new();
        for p in self.doc.images.iter().filter(|p| self.visible(p)) {
            let skip = self.top.saturating_sub(p.line);
            let row = p.line.saturating_sub(self.top);
            let n = (p.rows - skip).min(self.body() - row);
            let cols = p.cols.min(self.cols.saturating_sub(p.col));
            if n == 0 || cols == 0 {
                continue;
            }
            // Images are exactly whole cells, so cropping is in whole cells too.
            let _ = write!(
                b,
                "\x1b[{};{}H\x1b_Ga=p,q=2,C=1,i={},p=1,x=0,y={},w={},h={},c={cols},r={n}\x1b\\",
                row + 1,
                p.col + 1,
                p.img.id,
                skip * ch,
                cols * cw,
                n * ch,
            );
            now.insert(p.img.id);
        }
        // The picture the mouse rests on, large, below its line or above.
        if let Some((line, x, id)) = self.hover
            && let Some(y) = (0..self.body()).find(|&y| self.line_at(y) == line)
        {
            let below = self.body() - y - 1;
            let room = below.max(y).saturating_sub(1).max(1);
            if let Some((im, pc, pr)) = self.gfx.popup(id, self.cols.saturating_sub(2).max(1), room)
            {
                let top = if pr <= below {
                    y + 1
                } else {
                    y.saturating_sub(pr)
                };
                let left = x.min(self.cols.saturating_sub(pc));
                if !im.sent.get() {
                    im.transmit(b);
                }
                // A clear box, so no text shows through.
                for r in top..top + pr {
                    let _ = write!(b, "\x1b[{};{}H\x1b[0m{}", r + 1, left + 1, " ".repeat(pc));
                }
                let _ = write!(
                    b,
                    "\x1b[{};{}H\x1b_Ga=p,q=2,C=1,i={},p=1,z=1,c={pc},r={pr}\x1b\\",
                    top + 1,
                    left + 1,
                    im.id
                );
                now.insert(im.id);
            }
        }
        for id in self.placed.difference(&now) {
            let _ = write!(b, "\x1b_Ga=d,d=i,q=2,i={id},p=1\x1b\\");
        }
        self.placed = now;
        // Pictures inside text: one placement for each time one shows.
        let mut times: HashMap<u32, u32> = HashMap::new();
        for &(y, x, id, cols) in &inline {
            if !by_id.contains_key(&id) {
                continue;
            }
            let k = times.entry(id).or_default();
            *k += 1;
            let _ = write!(
                b,
                "\x1b[{};{}H\x1b_Ga=p,q=2,C=1,i={id},p={},x=0,y=0,w={},h={ch},c={cols},r=1\x1b\\",
                y + 1,
                x + 1,
                *k + 1,
                cols * cw,
            );
        }
        for (id, &before) in &self.inline_placed {
            for k in times.get(id).copied().unwrap_or(0) + 1..=before {
                let _ = write!(b, "\x1b_Ga=d,d=i,q=2,i={id},p={}\x1b\\", k + 1);
            }
        }
        self.inline_placed = times;
        self.draw_selected_pictures(b);
        self.draw_bottom(b);
        // The cursor, as in vim: a block to move and select with, not over
        // a picture; a bar to write with, where the annotation's caret is.
        if let Some((line, col)) = self.writing_at() {
            if let Some(y) = self.row_of(line) {
                let _ = write!(b, "\x1b[{};{}H\x1b[6 q\x1b[?25h", y + 1, col + 1);
            }
        } else if matches!(self.mode(), 1 | 3)
            && !self.in_picture(self.caret.0)
            && let Some(y) = self.row_of(self.caret.0)
        {
            let _ = write!(b, "\x1b[{};{}H\x1b[2 q", y + 1, self.caret.1 + 1);
            b.extend_from_slice(b"\x1b[?25h");
        }
        b.extend_from_slice(b"\x1b[?2026l");
    }

    /// The status parts, each in a box of its own: a gradient that rises
    /// from the page and ends at the gauge.
    fn boxes(&self, parts: Vec<(String, Mark)>) -> Vec<Cell> {
        let mut right = Vec::new();
        // Each part in a box of its own, each a shade stronger than the
        // one before: a gradient that ends at the gauge, in steps small
        // enough that it falls back to the page as softly as it rose. Without the
        // terminal's colours, parts are set apart by spaces instead.
        let boxed = self.gfx.fg_ok && self.gfx.bg_ok;
        let last = parts.len().saturating_sub(1);
        // Half blocks, each half a step of shade: (left, right) halves. A
        // right half block takes the left half's shade as its background;
        // a left one, going down, the right's, so the last can be none.
        let stripes = |halves: &[(u8, u8)]| -> Vec<Cell> {
            halves
                .iter()
                .flat_map(|&(l, r)| {
                    let (glyph, shade, ink) = if r >= l { ("▐", l, r) } else { ("▌", r, l) };
                    cells(
                        glyph,
                        &Style {
                            shade,
                            ink,
                            ..Style::default()
                        },
                    )
                })
                .collect()
        };
        for (k, (seg, mark)) in parts.into_iter().enumerate() {
            let shade = if boxed { 6 + 3 * k as u8 } else { 0 };
            let st = |dim: bool, accent: bool| Style {
                dim,
                accent,
                shade,
                ..Style::default()
            };
            match (boxed, k) {
                // Into the first box from the page, in six stripes.
                (true, 0) => {
                    right.extend(stripes(&[(1, 2), (3, 4), (5, 6)]));
                    right.extend(cells(" ", &st(false, false)));
                }
                // From the box before, a step at a time.
                (true, _) => {
                    let s = shade - 3;
                    right.extend(stripes(&[(s, s + 1), (s + 1, s + 2)]));
                }
                (false, 0) => {}
                (false, _) => right.extend(cells("  ", &st(false, false))),
            }
            match mark {
                Mark::Quiet => right.extend(cells(&seg, &st(true, false))),
                Mark::Act => right.extend(cells(&seg, &st(false, true))),
                Mark::Gauge => {
                    for c in seg.chars() {
                        right.extend(cells(&c.to_string(), &st(c != '━', false)));
                    }
                }
            }
            // Out of the last box into the page again, in six stripes.
            if boxed && k == last {
                right.extend(cells(" ", &st(false, false)));
                let f = |n: u8| (shade as u32 * n as u32 / 6) as u8;
                right.extend(stripes(&[(f(5), f(4)), (f(3), f(2)), (f(1), 0)]));
            }
        }
        right
    }

    fn draw_bottom(&self, b: &mut Vec<u8>) {
        if !self.bottom_line() {
            return;
        }
        let (text, st) = if self.typing {
            (format!("/{}", self.query), Style::default())
        } else if self.message.is_empty() {
            let search = if self.hl {
                self.search_status()
            } else {
                String::new()
            };
            (search, Style::default())
        } else {
            (
                self.message.clone(),
                Style {
                    dim: true,
                    ..Style::default()
                },
            )
        };
        let mut cs = cells(&text, &st);
        // Keys typed toward a command, as vim's showcmd shows them, lead the
        // status at the right; the mode, a dot in its colour, is
        // in the bottom left corner.
        let mode = self.mode();
        let mut lead = Vec::new();
        if !self.pending.is_empty() {
            lead.extend(cells(&self.pending, &Style::default()));
            lead.extend(cells("  ", &Style::default()));
        }
        let tag = cells(
            match mode {
                1..=3 => self.marks[mode as usize - 1].as_str(),
                _ => "",
            },
            &Style {
                mode,
                ..Style::default()
            },
        );
        let mut right = self.boxes(self.status());
        // The status runs to the edge; text alone keeps off the last column.
        let room = if right.is_empty() || self.typing {
            self.cols.saturating_sub(1)
        } else {
            self.cols
        };
        // The status goes while typing a search, where the cursor is at the
        // end of the line, and if the line is too narrow for it and text.
        if self.typing || width(&lead) + width(&right) + width(&tag) + 2 + 8 > room {
            right.clear();
        }
        lead.extend(right);
        let right = lead;
        // The mode in the first cell, then the text after a space; a
        // command has the whole line.
        let mut tag = tag;
        if !tag.is_empty() {
            tag.extend(cells(" ", &Style::default()));
        }
        let gap = if right.is_empty() { 0 } else { 2 };
        let left = room.saturating_sub(width(&right) + gap + width(&tag));
        // With nothing else to say: while writing, how to finish; else,
        // when a hint is due, how to see the keys; as fits.
        let hints = if self.edit.is_some() {
            self.writing_hints()
        } else if self.hint {
            self.help_hints()
        } else {
            Vec::new()
        };
        if cs.is_empty()
            && !self.typing
            && let Some(v) = hints
                .iter()
                .map(|v| crate::layout::hint_cells(v, &Style::default()))
                .find(|v| width(v) <= left)
        {
            cs = v;
        }
        if self.typing {
            // Keep the end of a long query, where the cursor is, in view.
            while width(&cs) > left && cs.len() > 1 {
                cs.remove(1);
            }
        } else {
            while width(&cs) > left {
                cs.pop();
            }
        }
        tag.extend(cs);
        let mut cs = tag;
        if !right.is_empty() {
            let pad = room.saturating_sub(width(&cs) + width(&right));
            cs.extend(cells(&" ".repeat(pad), &Style::default()));
            cs.extend(right);
        }
        let _ = write!(b, "\x1b[{};1H\x1b[0m\x1b[K", self.rows);
        self.write_line(
            b,
            &Line {
                cells: cs,
                ..Line::default()
            },
            room,
        );
        if self.typing {
            b.extend_from_slice(b"\x1b[6 q\x1b[?25h");
        }
    }

    /// Empties the screen but keeps the pictures in the terminal, for
    /// overlays and switching files: only their placements go.
    fn blank(&mut self, b: &mut Vec<u8>) {
        for id in self.placed.drain() {
            let _ = write!(b, "\x1b_Ga=d,d=i,q=2,i={id},p=1\x1b\\");
        }
        // Pictures inside text, each time one showed.
        for (id, n) in self.inline_placed.drain() {
            for k in 1..=n {
                let _ = write!(b, "\x1b_Ga=d,d=i,q=2,i={id},p={}\x1b\\", k + 1);
            }
        }
        self.hover = None;
        if self.tinted {
            let tint = self.gfx.tint();
            let _ = write!(b, "\x1b_Ga=d,d=i,q=2,i={}\x1b\\", tint.id);
            self.tinted = false;
        }
        b.extend_from_slice(b"\x1b[0m");
        for y in 0..self.rows {
            let _ = write!(b, "\x1b[{};1H\x1b[2K", y + 1);
        }
    }

    /// Clears the screen. Rex may drop pictures along with their
    /// placements, so all of them are sent again when next shown.
    fn clear(&mut self, b: &mut Vec<u8>) {
        b.extend_from_slice(b"\x1b[2J");
        self.placed.clear();
        self.inline_placed.clear();
        for im in self.gfx.imgs.values() {
            im.sent.set(false);
        }
    }

    /// The help screen's lines.
    /// The help screen: the page keys by what they do, then the keys of
    /// the file list and of a comment being written, and the mouse. With a
    /// filter, only what matches it, under its headings.
    fn help_lines(&self) -> Vec<Vec<Cell>> {
        let mut groups: Vec<(String, Vec<(String, &str)>)> = keys::SECTIONS
            .iter()
            .map(|t| (t.to_string(), Vec::new()))
            .collect();
        for (k, act, what) in keys::help_rows(&self.keys.page) {
            groups[keys::section(act)].1.push((k, what));
        }
        groups.push(("In the file list".into(), keys::help(&self.keys.list)));
        groups.push((
            "On an annotation's band".into(),
            keys::help(&self.keys.band),
        ));
        groups.push(("Writing an annotation".into(), keys::help(&self.keys.edit)));
        groups.push((
            "In the picture viewer".into(),
            keys::VIEWER
                .iter()
                .map(|(k, w)| (k.to_string(), *w))
                .collect(),
        ));
        groups.push((
            "Mouse".into(),
            keys::MOUSE
                .iter()
                .map(|(k, w)| (k.to_string(), *w))
                .collect(),
        ));
        let q = self.help_query.to_lowercase();
        if !q.is_empty() {
            for (title, rows) in &mut groups {
                if !title.to_lowercase().contains(&q) {
                    rows.retain(|(k, w)| {
                        k.to_lowercase().contains(&q) || w.to_lowercase().contains(&q)
                    });
                }
            }
        }
        // What is in force now comes first.
        let now = if self.edit.is_some() {
            "Writing an annotation"
        } else if self.list.is_some() {
            "In the file list"
        } else if self.visual.is_some() {
            keys::SECTIONS[1]
        } else if self.band_spot().is_some() {
            "On an annotation's band"
        } else {
            keys::SECTIONS[0]
        };
        if let Some(i) = groups.iter().position(|g| g.0 == now) {
            let g = groups.remove(i);
            groups.insert(0, g);
        }
        groups.retain(|(_, rows)| !rows.is_empty());
        let key_w = groups
            .iter()
            .flat_map(|(_, rows)| rows)
            .map(|(k, _)| width(&cells(k, &Style::default())))
            .max()
            .unwrap_or(0);
        let accent = Style {
            bold: true,
            accent: true,
            ..Style::default()
        };
        let bold = Style {
            bold: true,
            ..Style::default()
        };
        let dim = Style {
            dim: true,
            ..Style::default()
        };
        // Which mog this is, to tell after an upgrade, and what one is.
        let mut what = cells(
            "mog",
            &Style {
                italic: true,
                ..dim.clone()
            },
        );
        what.extend(cells(
            " (n.): a cat, especially one that does not have a pedigree.",
            &dim,
        ));
        let mut lines = vec![
            cells(&format!("mog {}", env!("CARGO_PKG_VERSION")), &accent),
            what,
            vec![],
        ];
        if groups.is_empty() {
            lines.push(cells(
                &format!("No keys match \"{}\".", self.help_query),
                &dim,
            ));
        }
        for (title, rows) in &groups {
            // The keys in force now are as usual, the rest dimmed; the
            // first is marked as the mode is in the corner, the file list,
            // which is no mode, plainly.
            let (list, band, writing) = (
                "In the file list",
                "On an annotation's band",
                "Writing an annotation",
            );
            let live = title == "Mouse"
                || if self.edit.is_some() {
                    title == writing
                } else if self.list.is_some() {
                    title == list
                } else {
                    title != list
                        && title != writing
                        && (title != band || self.band_spot().is_some())
                };
            let mode = if self.list.is_some() {
                0
            } else {
                self.mode().clamp(1, 3)
            };
            let mark = self.marks[mode.max(1) as usize - 1].as_str();
            let (head, key, text) = if live {
                (bold.clone(), bold.clone(), Style::default())
            } else {
                (
                    Style {
                        dim: true,
                        ..bold.clone()
                    },
                    dim.clone(),
                    dim.clone(),
                )
            };
            if title == now && !mark.is_empty() {
                let mut ln = cells(
                    mark,
                    &Style {
                        mode,
                        ..Style::default()
                    },
                );
                ln.extend(cells(&format!(" {title}"), &head));
                lines.push(ln);
            } else {
                lines.push(cells(title, &head));
            }
            for (k, what) in rows {
                let mut ln = cells(&format!("  {k:key_w$}   "), &key);
                ln.extend(cells(what, &text));
                lines.push(ln);
            }
            lines.push(vec![]);
        }
        let path = crate::config::default_path()
            .map(|p| tilde(&p))
            .unwrap_or_else(|| "~/.config/mog/config.toml".into());
        lines.push(cells(
            &format!("Keys and styles can be set in {path};"),
            &dim,
        ));
        lines.push(cells("mog --print-config shows every setting.", &dim));
        lines.push(cells("Counts work as in vim, as in 5j or 3ctrl-d.", &dim));
        lines.push(cells(
            if self.help_query.is_empty() {
                "/ searches the keys; j k scroll; any other key goes back."
            } else {
                "/ searches again, Esc clears; j k scroll; any other key goes back."
            },
            &dim,
        ));
        lines
    }

    /// Rows the help has for its lines: all, but for a bottom line while a
    /// search is typed or kept.
    fn help_rows(&self) -> usize {
        let bottom =
            self.help_typing || !self.help_query.is_empty() || self.help_lines().len() > self.rows;
        self.rows.saturating_sub(usize::from(bottom)).max(1)
    }

    /// How far the help can scroll.
    fn help_max(&self) -> usize {
        self.help_lines().len().saturating_sub(self.help_rows())
    }

    fn draw_help(&mut self, b: &mut Vec<u8>) {
        b.extend_from_slice(b"\x1b[?2026h\x1b[?25l\x1b[0m");
        self.blank(b);
        self.help_top = self.help_top.min(self.help_max());
        let lines = self.help_lines();
        let rows = self.help_rows();
        for (y, cs) in lines.into_iter().skip(self.help_top).take(rows).enumerate() {
            let _ = write!(b, "\x1b[{};1H", y + 1);
            self.write_line(
                b,
                &Line {
                    cells: cs,
                    ..Line::default()
                },
                self.cols,
            );
        }
        if rows < self.rows {
            let (text, st) = if self.help_typing {
                (format!("/{}", self.help_query), Style::default())
            } else if self.help_query.is_empty() {
                (String::new(), Style::default())
            } else {
                (
                    format!("keys matching \"{}\"", self.help_query),
                    Style {
                        dim: true,
                        ..Style::default()
                    },
                )
            };
            let mut cs = cells(&text, &st);
            // Where the view is in the keys, as on the page.
            let total = self.help_lines().len();
            let right = match gauge(self.help_top, rows, total) {
                Some(g) if !self.help_typing => self.boxes(vec![(g, Mark::Gauge)]),
                _ => Vec::new(),
            };
            let room = if right.is_empty() {
                self.cols.saturating_sub(1)
            } else {
                self.cols
            };
            if !right.is_empty() {
                let pad = room.saturating_sub(width(&cs) + width(&right));
                cs.extend(cells(&" ".repeat(pad), &Style::default()));
                cs.extend(right);
            }
            let _ = write!(b, "\x1b[{};1H\x1b[0m\x1b[K", self.rows);
            self.write_line(
                b,
                &Line {
                    cells: cs,
                    ..Line::default()
                },
                room,
            );
            if self.help_typing {
                b.extend_from_slice(b"\x1b[?25h");
            }
        }
        b.extend_from_slice(b"\x1b[?2026l");
    }

    /// The first file the list shows, so that the selected one is in view.
    fn list_top(&self, sel: usize) -> usize {
        let room = self.rows.saturating_sub(LIST_HEAD + 2).max(1);
        (sel + 1).saturating_sub(room)
    }

    fn draw_list(&mut self, b: &mut Vec<u8>, sel: usize) {
        b.extend_from_slice(b"\x1b[?2026h\x1b[?25l\x1b[0m");
        self.blank(b);
        let dim = Style {
            dim: true,
            ..Style::default()
        };
        let mut lines = vec![
            cells(
                "Open files",
                &Style {
                    bold: true,
                    accent: true,
                    ..Style::default()
                },
            ),
            vec![],
        ];
        let top = self.list_top(sel);
        let room = self.rows.saturating_sub(LIST_HEAD + 2).max(1);
        for (i, e) in self.files.iter().enumerate().skip(top).take(room) {
            let mut ln = cells(
                &format!(
                    "{} {}{}",
                    if i == self.cur { '•' } else { ' ' },
                    e.name,
                    match (self.unread(i), e.review) {
                        (true, true) => "  (changed)  review",
                        (false, true) => "  review",
                        (true, false) => "  (changed)",
                        (false, false) => "",
                    }
                ),
                &Style {
                    bold: i == self.cur,
                    ..Style::default()
                },
            );
            if let Some(k) = &e.key
                && let Some(d) = k.parent()
            {
                ln.extend(cells(&format!("  {}", tilde(d)), &dim));
            }
            if i == sel {
                for c in &mut ln {
                    c.st.mark = true;
                }
            }
            lines.push(ln);
        }
        lines.push(vec![]);
        lines.push(cells(
            "Enter shows the file, x closes it, o moves it to a pane of its own, Esc goes back.",
            &dim,
        ));
        for (y, cs) in lines.into_iter().take(self.rows).enumerate() {
            let _ = write!(b, "\x1b[{};1H", y + 1);
            self.write_line(
                b,
                &Line {
                    cells: cs,
                    ..Line::default()
                },
                self.cols,
            );
        }
        b.extend_from_slice(b"\x1b[?2026l");
    }

    /// Leaves the file list for the page.
    fn close_list(&mut self, b: &mut Vec<u8>) {
        self.list = None;
        self.drawn_top = None;
        self.blank(b);
    }

    /// Handles a key in the file list and reports whether to quit.
    fn list_key(&mut self, k: KeyInput, sel: usize, b: &mut Vec<u8>) -> bool {
        let Some(act) = keys::dispatch(&mut self.keys.list.map, k) else {
            return false;
        };
        let last = self.files.len() - 1;
        match act {
            Act::Down => self.list = Some((sel + 1).min(last)),
            Act::Up => self.list = Some(sel.saturating_sub(1)),
            Act::Top => self.list = Some(0),
            Act::Bottom => self.list = Some(last),
            Act::Help => self.help = true,
            Act::Pick => {
                self.close_list(b);
                self.switch(sel, b);
            }
            Act::Close | Act::Pop => {
                let gone = if act == Act::Close {
                    self.close(sel, b)
                } else {
                    self.pop(sel, b)
                };
                if gone {
                    return true;
                }
                self.list = Some(sel.min(self.files.len() - 1));
            }
            Act::ListNext => self.list = Some((sel + 1) % (last + 1)),
            Act::ListPrev => self.list = Some((sel + last) % (last + 1)),
            Act::Leave => self.close_list(b),
            _ => {}
        }
        false
    }

    fn write_line(&self, b: &mut Vec<u8>, ln: &Line, w: usize) {
        let mut cur = Style::default();
        let mut used = 0;
        for c in &ln.cells {
            if used + c.w > w {
                break;
            }
            let st = if c.st.code && !ln.fill {
                inline_code(&c.st)
            } else {
                Cow::Borrowed(&c.st)
            };
            if *st != cur {
                self.sgr(b, &cur, &st);
                cur = st.into_owned();
            }
            b.extend_from_slice(c.s.as_bytes());
            used += c.w;
        }
        let fill = ln.fill_w.min(w).saturating_sub(used);
        if ln.fill && fill > 0 {
            let code = Style {
                code: !ln.band,
                band: ln.band,
                ..Style::default()
            };
            self.sgr(b, &cur, &code);
            cur = code;
            b.extend(std::iter::repeat_n(b' ', fill));
        }
        self.sgr(b, &cur, &Style::default());
    }

    fn sgr(&self, b: &mut Vec<u8>, from: &Style, to: &Style) {
        if from.link != to.link {
            let _ = write!(b, "\x1b]8;;{}\x1b\\", to.link.as_deref().unwrap_or(""));
        }
        b.extend_from_slice(b"\x1b[0");
        for (on, code) in [
            (to.bold, ";1"),
            (to.dim, ";2"),
            (to.italic, ";3"),
            (to.under, ";4"),
            (to.strike, ";9"),
            (to.hidden, ";8"),
            (to.line && !(self.gfx.fg_ok && self.gfx.bg_ok), ";2"),
            (to.accent, ";36"),
        ] {
            if on {
                b.extend_from_slice(code.as_bytes());
            }
        }
        if to.line && self.gfx.fg_ok && self.gfx.bg_ok {
            let (f, g) = (self.gfx.fg, self.gfx.bg);
            let m = |k: usize| (g[k] as u32 * (100 - LINE_MIX) + f[k] as u32 * LINE_MIX + 50) / 100;
            let _ = write!(b, ";38;2;{};{};{}", m(0), m(1), m(2));
        }
        if let Some(i) = to.fg {
            let _ = match i {
                0..8 => write!(b, ";{}", 30 + i),
                8..16 => write!(b, ";{}", 90 + i - 8),
                _ => write!(b, ";38;5;{i}"),
            };
        }
        if to.removed {
            b.extend_from_slice(b";9");
        }
        // Code blocks are shaded, under whatever marks their text.
        if to.code && !(to.added || to.removed || to.was) {
            let bg = self.gfx.bg;
            if self.gfx.bg_ok {
                let mix = |x: u8| {
                    if dark(bg) {
                        x as u32 + (255 - x as u32) * 10 / 100
                    } else {
                        x as u32 * 93 / 100
                    }
                };
                let _ = write!(b, ";48;2;{};{};{}", mix(bg[0]), mix(bg[1]), mix(bg[2]));
            } else if to.fg.is_none() {
                b.extend_from_slice(b";33");
            }
        }
        if (to.shade > 0 || to.ink > 0) && self.gfx.fg_ok && self.gfx.bg_ok {
            let (f, g) = (self.gfx.fg, self.gfx.bg);
            // Shades show less on a light background: half again there.
            let light = !dark(g);
            let m = |p: u8, k: usize| {
                let p = if light { p as u32 * 3 / 2 } else { p as u32 };
                (g[k] as u32 * (100 - p) + f[k] as u32 * p + 50) / 100
            };
            if to.ink > 0 {
                let _ = write!(
                    b,
                    ";38;2;{};{};{}",
                    m(to.ink, 0),
                    m(to.ink, 1),
                    m(to.ink, 2)
                );
            }
            if to.shade > 0 {
                let p = to.shade;
                let _ = write!(b, ";48;2;{};{};{}", m(p, 0), m(p, 1), m(p, 2));
            }
        }
        // Then what marks it, the strongest last, as each may set what the
        // one before did.
        let st = &self.styles;
        let bg = self.gfx.bg_ok.then_some(self.gfx.bg);
        for (on, paint) in [
            (to.added, &st.added),
            (to.removed || to.was, &st.removed),
            (to.band, &st.band),
            (to.hilite, &st.highlight),
            (to.editing, &st.editing),
            (to.found == 1, &st.found),
            (to.found == 2, &st.current),
            (to.mark, &st.selection),
            (to.mode == 1, &st.mode_normal),
            (to.mode == 2, &st.mode_insert),
            (to.mode == 3, &st.mode_visual),
            (to.key, &st.key),
        ] {
            if on {
                paint.sgr(b, bg);
            }
        }
        b.push(b'm');
    }

    /// Whether the cursor passes over line `i`: under a picture, or in
    /// visual mode a band, which is not part of the page.
    fn no_rest(&self, i: usize) -> bool {
        if self.in_picture(i) {
            return true;
        }
        let Some((_, a)) = self.visual else {
            return false;
        };
        // Started on a band, it keeps to the band; else bands are not
        // part of the page.
        match self.band_of_line(a.0) {
            Some(j) => self.band_of_line(i) != Some(j),
            None => self.doc.lines.get(i).is_some_and(|l| l.band),
        }
    }

    /// Which of `bands` line `i` is in.
    fn band_of_line(&self, i: usize) -> Option<usize> {
        self.bands
            .iter()
            .position(|&(s, n, _)| (s..s + n).contains(&i))
    }

    fn in_picture(&self, line: usize) -> bool {
        self.doc
            .images
            .iter()
            .any(|p| (p.line..p.line + p.rows).contains(&line))
    }

    /// Starting columns of the query's matches on line `i`. A match only in
    /// text that is not drawn, such as under a picture, counts as column 0.
    fn match_cols(&self, i: usize) -> Vec<usize> {
        let ln = &self.doc.lines[i];
        let cols: Vec<usize> = occurrences(ln, &self.query)
            .iter()
            .map(|&(start, _)| column(ln, start))
            .collect();
        if cols.is_empty()
            && ln
                .searchable()
                .to_lowercase()
                .contains(&self.query.to_lowercase())
        {
            return vec![0];
        }
        cols
    }

    /// Moves to the next match in direction `dir`, match by match.
    fn search(&mut self, dir: isize) {
        let n = self.doc.lines.len();
        if self.query.is_empty() || n == 0 {
            return;
        }
        // Where to search from: the current match, or the top of the view.
        let (line, col) = match self.matched {
            Some((l, c)) => (l, c as isize),
            None => (self.caret.0.min(n - 1), self.caret.1 as isize),
        };
        for k in 0..=n {
            let i = (line as isize + dir * k as isize).rem_euclid(n as isize) as usize;
            let cols = self.match_cols(i);
            let pick = match (k, dir > 0) {
                (0, true) => cols.into_iter().find(|&c| c as isize > col),
                (0, false) => cols.into_iter().rev().find(|&c| (c as isize) < col),
                (_, true) => cols.into_iter().next(),
                (_, false) => cols.into_iter().next_back(),
            };
            let Some(c) = pick else { continue };
            self.matched = Some((i, c));
            self.hl = true;
            self.caret = (i, c);
            self.want = c;
            // Under a pinned header counts as out of view.
            let pin = self.pinned().map_or(0, |p| p.1);
            if i < self.top + pin || i >= self.top + self.body() {
                self.top = i.saturating_sub(self.body() / 3);
                self.clamp();
            }
            // In view but in the margin, the view moves, as for any motion,
            // so that the cursor is not moved off the match instead.
            self.follow();
            return;
        }
        self.matched = None;
        self.hl = false;
        self.message = format!("not found: {}", self.query);
    }

    /// Switches between the page and its source, keeping the same block at
    /// the top of the view.
    fn toggle_source(&mut self, b: &mut Vec<u8>) {
        let starts = block_starts(&self.src);
        let here = self.doc.lines.get(self.top).map_or(0, |l| l.src);
        // Line `src` is a block index on the page and a source line in the
        // source view; translate it to the other one.
        let target = if self.source {
            starts.iter().rposition(|&s| s <= here).unwrap_or(0)
        } else {
            starts.get(here).copied().unwrap_or(0)
        };
        self.source = !self.source;
        self.relayout(b);
        self.top = self
            .doc
            .lines
            .iter()
            .position(|l| l.src == target)
            .unwrap_or(0);
        self.clamp();
        self.drawn_top = None;
        self.clear(b);
    }

    /// Tints pictures the selection touches, since the selected text under
    /// them cannot be seen: a translucent 1x1 image stretched over each.
    fn draw_selected_pictures(&mut self, b: &mut Vec<u8>) {
        let touched: Vec<(usize, usize, usize, usize)> = match self.picked() {
            Some(Picked::Flow(s, e)) => self
                .doc
                .images
                .iter()
                .filter(|p| self.visible(p) && p.line <= e.0 && s.0 < p.line + p.rows)
                .map(|p| {
                    let skip = self.top.saturating_sub(p.line);
                    let row = p.line.saturating_sub(self.top);
                    let rows = (p.rows - skip).min(self.body() - row);
                    (
                        row,
                        p.col,
                        rows,
                        p.cols.min(self.cols.saturating_sub(p.col)),
                    )
                })
                .collect(),
            _ => Vec::new(),
        };
        if touched.is_empty() && !self.tinted {
            return;
        }
        let tint = self.gfx.tint();
        let _ = write!(b, "\x1b_Ga=d,d=i,q=2,i={}\x1b\\", tint.id);
        self.tinted = !touched.is_empty();
        if !self.tinted {
            return;
        }
        if !tint.sent.get() {
            tint.transmit(b);
        }
        for (k, (row, col, rows, cols)) in touched.into_iter().enumerate() {
            if rows == 0 || cols == 0 {
                continue;
            }
            let _ = write!(
                b,
                "\x1b[{};{}H\x1b_Ga=p,q=2,C=1,z=1,i={},p={},c={cols},r={rows}\x1b\\",
                row + 1,
                col + 1,
                tint.id,
                k + 1
            );
        }
    }

    /// The table and cell under a document position.
    fn table_at(&self, (i, x): (usize, usize)) -> Option<TableCell> {
        self.doc
            .tables
            .iter()
            .enumerate()
            .find_map(|(t, tb)| Some((t, tb.cell_at(i, x)?)))
    }

    /// What the selection covers. A drag inside one table cell stays in that
    /// cell; one across cells of a table picks whole cells.
    fn picked(&self) -> Option<Picked> {
        if self.block.is_some() {
            return self.block;
        }
        let (a, h) = self.sel?;
        // One character is a selection in visual mode, a click otherwise.
        if a == h && self.visual.is_none() {
            return None;
        }
        let (s, e) = if a <= h { (a, h) } else { (h, a) };
        Some(match (self.table_at(a), self.table_at(h)) {
            (Some((t, ca)), Some((th, ch))) if t == th && ca == ch => {
                Picked::Cell { t, cell: ca, s, e }
            }
            (Some((t, ca)), Some((th, ch))) if t == th => Picked::Cells {
                t,
                rows: (ca.0.min(ch.0), ca.0.max(ch.0)),
                cols: (ca.1.min(ch.1), ca.1.max(ch.1)),
            },
            _ => Picked::Flow(s, e),
        })
    }

    /// The selected columns of document line `i`, inclusive.
    fn selected_cols(&self, i: usize) -> Option<(usize, usize)> {
        let in_band = self.visual.and_then(|(_, a)| self.band_of_line(a.0));
        if self.doc.lines.get(i).is_some_and(|l| l.band) && in_band.is_none() {
            return None;
        }
        let flow = |s: (usize, usize), e: (usize, usize)| {
            if i < s.0 || i > e.0 {
                return None;
            }
            let from = if i == s.0 { s.1 } else { 0 };
            let to = if i == e.0 { e.1 } else { usize::MAX };
            Some((from, to))
        };
        match self.picked()? {
            Picked::Flow(s, e) => flow(s, e),
            Picked::Cell { t, cell, s, e } => {
                let tb = &self.doc.tables[t];
                if !tb.in_row(cell.0, i) {
                    return None;
                }
                let (cs, ce) = tb.cols[cell.1];
                let (from, to) = flow(s, e)?;
                let (from, to) = (from.max(cs), to.min(ce - 1));
                (from <= to).then_some((from, to))
            }
            Picked::Cells { t, rows, cols } => {
                let tb = &self.doc.tables[t];
                (rows.0..=rows.1)
                    .any(|r| tb.in_row(r, i))
                    .then(|| (tb.cols[cols.0].0, tb.cols[cols.1].1 - 1))
            }
        }
    }

    /// Copies the selection to the clipboard and says how much it was.
    fn copy(&mut self, b: &mut Vec<u8>) {
        let text = self.selected_text();
        self.register = (text.clone(), self.visual.is_some_and(|v| v.0));
        let data = base64::engine::general_purpose::STANDARD.encode(&text);
        let _ = write!(b, "\x1b]52;c;{data}\x1b\\");
        let plural =
            |n: usize, what: &str| format!("copied {n} {what}{}", if n == 1 { "" } else { "s" });
        self.message = match self.picked() {
            Some(Picked::Cell { .. }) => plural(1, "cell"),
            Some(Picked::Cells { rows, cols, .. }) => {
                plural((rows.1 - rows.0 + 1) * (cols.1 - cols.0 + 1), "cell")
            }
            _ => plural(text.lines().count(), "line"),
        };
    }

    /// The document position under a mouse report.
    fn position(&self, m: Mouse) -> (usize, usize) {
        let last = self.doc.lines.len().saturating_sub(1);
        (self.line_at(m.row).min(last), m.col)
    }

    /// Handles a mouse report and reports whether to quit.
    fn mouse(&mut self, m: Mouse, b: &mut Vec<u8>) -> bool {
        if self.viewer.is_some() {
            self.viewer_mouse(m, b);
            return false;
        }
        if self.help {
            match m.button {
                // The wheel scrolls the keys, three lines at a time.
                64 | 65 => {
                    let step = if m.button == 64 { -3 } else { 3 };
                    self.help_top = self
                        .help_top
                        .saturating_add_signed(step)
                        .min(self.help_max());
                }
                // Moving the mouse, or a drag, leaves it open.
                _ if m.release || m.button & 32 != 0 => {}
                _ => {
                    self.key(KeyInput::new(Key::Esc, Mods::NONE), b);
                }
            }
            return false;
        }
        if let Some(sel) = self.list {
            match m.button {
                64 => self.list = Some(sel.saturating_sub(1)),
                65 => self.list = Some((sel + 1).min(self.files.len() - 1)),
                0 if !m.release => {
                    let i = (self.list_top(sel) + m.row).wrapping_sub(LIST_HEAD);
                    if m.row >= LIST_HEAD && i < self.files.len() {
                        self.close_list(b);
                        self.switch(i, b);
                    }
                }
                _ => {}
            }
            return false;
        }
        match m.button {
            64 | 65 => {
                self.scroll(if m.button == 64 { -3 } else { 3 });
                if self.dragging {
                    let pos = self.position(m);
                    if let Some(sel) = &mut self.sel {
                        sel.1 = pos;
                    }
                }
            }
            0 if !m.release && self.edit.is_some() => {
                // A press outside the band being written saves it.
                let pos = self.position(m);
                let k = self.edit.as_ref().map(|e| e.note);
                if !self
                    .bands
                    .iter()
                    .any(|&(s, n, j)| Some(j) == k && (s..s + n).contains(&pos.0))
                {
                    self.finish_edit();
                }
            }
            0 if !m.release => {
                self.message.clear();
                let pos = self.position(m);
                let hit = self.table_at(pos);
                let now = Instant::now();
                let n = match self.clicks {
                    Some((at, cell, n)) if Some(cell) == hit && now - at < DOUBLE_CLICK => n + 1,
                    _ => 1,
                };
                self.clicks = hit.map(|h| (now, h, n));
                self.block = None;
                if let Some((t, (r, c))) = hit
                    && n >= 2
                {
                    // Twice picks the cell, or a header's column; three times
                    // the row.
                    let tb = &self.doc.tables[t];
                    let (rows, cols) = (tb.rows.len() - 1, tb.cols.len() - 1);
                    let (rows, cols) = match (n, r) {
                        (2, 0) => ((0, rows), (c, c)),
                        (2, _) => ((r, r), (c, c)),
                        _ => ((r, r), (0, cols)),
                    };
                    self.block = Some(Picked::Cells { t, rows, cols });
                    self.sel = None;
                    self.dragging = false;
                    self.copy(b);
                    return false;
                }
                self.visual = None;
                self.sel = Some((pos, pos));
                self.dragging = true;
            }
            32 if self.dragging => {
                // Dragging against the top or bottom edge scrolls.
                if m.row == 0 {
                    self.scroll(-1);
                } else if m.row + 1 >= self.body() {
                    self.scroll(1);
                }
                let pos = self.position(m);
                if let Some(sel) = &mut self.sel {
                    sel.1 = pos;
                }
            }
            0 if self.dragging => {
                self.dragging = false;
                if self.picked().is_none() {
                    // A click; on a comment, it edits the comment, and
                    // anywhere it puts the cursor there.
                    // On a diagram or picture, it shows it on its own.
                    if let Some(p) = self.sel.and_then(|s| self.picture_at(s.0)) {
                        self.sel = None;
                        self.open_viewer(&p, Some((m.col, m.row)), b);
                        return false;
                    }
                    let line = self.sel.map(|s| s.0.0);
                    if let Some((at, _)) = self.sel {
                        self.go(at);
                    }
                    self.sel = None;
                    if let Some(&(_, _, k)) = self
                        .bands
                        .iter()
                        .find(|&&(s, n, _)| line.is_some_and(|l| (s..s + n).contains(&l)))
                    {
                        self.edit_note(k);
                    }
                    return false;
                }
                self.copy(b);
            }
            _ => {}
        }
        false
    }

    /// The selected text. A picture with text of its own, such as a
    /// diagram, gives that text once; blank rows under pictures are left out.
    fn selected_text(&self) -> String {
        let tsv = |row: &[String]| row.join("\t");
        let (s, e) = match self.picked() {
            None => return String::new(),
            Some(Picked::Flow(s, e)) => (s, e),
            Some(Picked::Cell { t, cell, s, e }) => {
                // The selected part of each line of the cell, rejoined.
                let tb = &self.doc.tables[t];
                let mut words = Vec::new();
                for i in s.0..=e.0 {
                    if !tb.in_row(cell.0, i) {
                        continue;
                    }
                    let Some((from, to)) = self.selected_cols(i) else {
                        continue;
                    };
                    let (text, _) = current_text(&self.doc.lines[i].cells, from, to);
                    if !text.trim().is_empty() {
                        words.push(text.trim().to_string());
                    }
                }
                return words.join(" ");
            }
            Some(Picked::Cells { t, rows, cols }) => {
                let tb = &self.doc.tables[t];
                return (rows.0..=rows.1)
                    .filter(|&r| !tb.text[r].is_empty())
                    .map(|r| tsv(&tb.text[r][cols.0..=cols.1]))
                    .collect::<Vec<_>>()
                    .join("\n");
            }
        };
        let mut out: Vec<String> = Vec::new();
        let mut pictures = HashSet::new();
        let mut rows = HashSet::new();
        for i in s.0..=e.0 {
            // mog's own line above a changed picture is not the file's, nor
            // is an annotation's band.
            if self.doc.lines[i].flip || self.doc.lines[i].band {
                continue;
            }
            // Table rows come whole, as tab-separated cells; rules not at all.
            if let Some((t, tb)) = self
                .doc
                .tables
                .iter()
                .enumerate()
                .find(|(_, tb)| (tb.line..tb.line + tb.lines).contains(&i))
            {
                if let Some(r) = (0..tb.rows.len()).find(|&r| tb.in_row(r, i))
                    && rows.insert((t, r))
                    && !tb.text[r].is_empty()
                {
                    out.push(tsv(&tb.text[r]));
                }
                continue;
            }
            let pic = self
                .doc
                .images
                .iter()
                .enumerate()
                .find(|(_, p)| (p.line..p.line + p.rows).contains(&i));
            if let Some((k, p)) = pic
                && !p.text.is_empty()
            {
                if pictures.insert(k) {
                    out.push(p.text.clone());
                }
                continue;
            }
            let Some((from, to)) = self.selected_cols(i) else {
                continue;
            };
            let (text, gone) = current_text(&self.doc.lines[i].cells, from, to);
            let text = text.trim_end().to_string();
            // A line of removed text only, or empty under a picture.
            if (pic.is_some() || gone) && text.is_empty() {
                continue;
            }
            out.push(text);
        }
        out.join("\n")
    }

    /// Handles a key press and reports whether to quit.
    fn key(&mut self, k: KeyInput, b: &mut Vec<u8>) -> bool {
        self.hint = false;
        self.quit_armed = std::mem::take(&mut self.quit_asked);
        let had_op = self.op.is_some();
        let quit = self.handle_key(k, b);
        self.onto_band_text();
        // An operator acts once its motion is made; anything else drops it.
        if let Some(op) = self.op {
            if let Some(m) = self.last_motion.take() {
                self.op = None;
                self.pending.clear();
                self.apply_motion(op, m, b);
            } else if had_op
                && op.object.is_none()
                && self.awaiting.is_none()
                && self.count.is_none()
                && !self.keys.page.map.is_ongoing()
            {
                self.op = None;
                self.pending.clear();
            }
        }
        self.last_motion = None;
        // In visual mode the selection follows the cursor.
        self.sync_visual();
        self.prune_empty();
        quit
    }

    fn handle_key(&mut self, k: KeyInput, b: &mut Vec<u8>) -> bool {
        if self.viewer.is_some() {
            self.viewer_key(k, b);
            return false;
        }
        if self.help {
            // Typing a search filters the keys as it goes.
            if self.help_typing {
                let plain = !k.mods().intersects(Mods::CTRL | Mods::ALT | Mods::SUPER);
                match k.key() {
                    Key::Enter => self.help_typing = false,
                    Key::Esc => {
                        self.help_typing = false;
                        self.help_query.clear();
                    }
                    Key::Char('c') if k.mods() == Mods::CTRL => {
                        self.help_typing = false;
                        self.help_query.clear();
                    }
                    Key::Backspace => {
                        if self.help_query.pop().is_none() {
                            self.help_typing = false;
                        }
                    }
                    Key::Char(c) if plain => self.help_query.push(c),
                    _ => {}
                }
                self.help_top = 0;
                return false;
            }
            // Scroll keys scroll a help taller than the pane.
            let act = keys::dispatch(&mut self.keys.page.map, k);
            if self.keys.page.map.is_ongoing() {
                return false;
            }
            let half = self.help_rows() as isize / 2;
            let step = match act {
                Some(Act::Down) => 1,
                Some(Act::Up) => -1,
                Some(Act::PageDown | Act::HalfDown) => half,
                Some(Act::PageUp | Act::HalfUp) => -half,
                Some(Act::Find) => {
                    self.help_typing = true;
                    self.help_query.clear();
                    self.help_top = 0;
                    return false;
                }
                Some(Act::Escape) if !self.help_query.is_empty() => {
                    self.help_query.clear();
                    self.help_top = 0;
                    return false;
                }
                _ => 0,
            };
            if step != 0 && self.help_max() > 0 {
                self.help_top = self
                    .help_top
                    .saturating_add_signed(step)
                    .min(self.help_max());
                return false;
            }
            self.help = false;
            self.help_top = 0;
            self.help_query.clear();
            self.drawn_top = None;
            self.blank(b);
            return false;
        }
        self.message.clear();
        if self.edit.is_some() {
            self.edit_key(k);
            return false;
        }
        if let Some(sel) = self.list {
            return self.list_key(k, sel, b);
        }
        if self.typing {
            let plain = !k.mods().intersects(Mods::CTRL | Mods::ALT | Mods::SUPER);
            match k.key() {
                Key::Enter => {
                    self.typing = false;
                    self.matched = None;
                    self.search(1);
                }
                Key::Esc => self.typing = false,
                Key::Char('c') if k.mods() == Mods::CTRL => self.typing = false,
                Key::Backspace => {
                    if self.query.pop().is_none() {
                        self.typing = false;
                    }
                }
                Key::Char(c) if plain => self.query.push(c),
                _ => {}
            }
            self.clamp();
            return false;
        }
        // The character r puts in place of those under the cursor.
        if let Some(n) = self.replacing.take() {
            self.pending.clear();
            if let Key::Char(c) = k.key()
                && !k.mods().intersects(Mods::CTRL | Mods::ALT | Mods::SUPER)
                && let Some((note, at)) = self.band_spot()
            {
                let text = self.notes[note].text.clone();
                let mut cs: Vec<char> = text.chars().collect();
                if at + n <= bandtext::line_end(&cs, at) {
                    self.snapshot(note, text, at);
                    cs.splice(at..at + n, std::iter::repeat_n(c, n));
                    self.set_note(note, cs.into_iter().collect(), at + n - 1);
                }
            }
            return false;
        }
        // The character f, F, t or T waits for.
        if let Some((fwd, till)) = self.awaiting.take() {
            self.pending.clear();
            let n = self.count.take().unwrap_or(1);
            if let Key::Char(c) = k.key()
                && !k.mods().intersects(Mods::CTRL | Mods::ALT | Mods::SUPER)
            {
                self.last_find = Some((c, fwd, till));
                self.find_char(c, fwd, till, n);
                self.last_motion = Some(match (fwd, till) {
                    (true, false) => Act::FindFwd,
                    (true, true) => Act::TillFwd,
                    (false, false) => Act::FindBack,
                    (false, true) => Act::TillBack,
                });
            }
            return false;
        }
        if let Key::Char(c) = k.key()
            && k.mods() == Mods::NONE
            && !self.keys.page.map.is_ongoing()
            && let Some(d) = c.to_digit(10)
            && (d > 0 || self.count.is_some())
        {
            self.count = Some((self.count.unwrap_or(0) * 10 + d as usize).min(99_999));
            self.pending.push(c);
            return false;
        }
        let plain = !k.mods().intersects(Mods::CTRL | Mods::ALT | Mods::SUPER);
        // An operator waits for what it acts on: a text object after i or
        // a, itself again for whole lines, or else a motion.
        if let Some(op) = self.op {
            if let Some(inner) = op.object {
                self.op = None;
                self.pending.clear();
                if let Key::Char(c @ ('w' | 'W')) = k.key()
                    && plain
                {
                    self.apply_object(op, inner, c == 'W', b);
                }
                return false;
            }
            if let Key::Char(c @ ('i' | 'a')) = k.key()
                && plain
            {
                self.op = Some(Op {
                    object: Some(c == 'i'),
                    ..op
                });
                self.pending.push(c);
                return false;
            }
            let again = matches!(
                (op.act, k.key()),
                (Act::Yank, Key::Char('y'))
                    | (Act::Delete, Key::Char('d'))
                    | (Act::Change, Key::Char('c'))
            );
            if again && plain {
                self.op = None;
                self.pending.clear();
                let n = self.count.take().unwrap_or(1);
                self.apply_lines(op, n, b);
                return false;
            }
        }
        // Visual mode in a band: d, x, c and y take what is selected.
        if let Some((lines, a)) = self.visual
            && let Some(j) = self.band_of_line(a.0)
            && plain
            && let Key::Char(c @ ('d' | 'x' | 'c' | 'y')) = k.key()
        {
            let note = self.bands[j].2;
            let (Some(x), Some(y)) = (self.band_index(note, a), self.band_index(note, self.caret))
            else {
                return false;
            };
            let cs: Vec<char> = self.notes[note].text.chars().collect();
            let (mut lo, mut hi) = (x.min(y), (x.max(y) + 1).min(cs.len()));
            if lines {
                lo = bandtext::line_start(&cs, lo);
                hi = bandtext::line_end(&cs, hi.saturating_sub(1));
                if c != 'c' {
                    if hi < cs.len() {
                        hi += 1;
                    } else {
                        lo = lo.saturating_sub(1);
                    }
                }
            }
            self.visual = None;
            self.sel = None;
            let act = match c {
                'y' => Act::Yank,
                'c' => Act::Change,
                _ => Act::Delete,
            };
            self.band_op(act, note, lo, hi, lines && c != 'c', b);
            return false;
        }
        // On a band, vim's editing commands come before the page's keys.
        if self.op.is_none()
            && self.visual.is_none()
            && !self.keys.page.map.is_ongoing()
            && let Some((note, at)) = self.band_spot()
            && let Some(act) = keys::dispatch(&mut self.keys.band.map, k)
        {
            self.pending.clear();
            let n = self.count.take().unwrap_or(1);
            self.band_command(act, note, at, n, b);
            return false;
        }
        let Some(act) = keys::dispatch(&mut self.keys.page.map, k) else {
            if self.keys.page.map.is_ongoing() {
                if let Key::Char(c) = k.key() {
                    self.pending.push(c);
                }
            } else {
                // A key that does nothing: perhaps a guess.
                self.hint = self.pending.is_empty() && self.count.is_none();
                self.count = None;
                self.pending.clear();
            }
            return false;
        };
        self.pending.clear();
        if keys::is_motion(act) {
            self.last_motion = Some(act);
        }
        let n = self.count.take().unwrap_or(1) as isize;
        let page = self.body().saturating_sub(2).max(1) as isize;
        let half = (self.body() / 2).max(1) as isize;
        match act {
            // Annotations not sent are the only work mog can lose: q asks
            // first, ZZ sends them, as vim writes, and ZQ drops them.
            Act::Quit => {
                let n = self.all_notes();
                if n == 0 || self.quit_armed {
                    return true;
                }
                self.quit_asked = true;
                self.message = format!(
                    "{n} unsent annotation{}: {} sends and quits, {} quits anyway",
                    if n == 1 { "" } else { "s" },
                    self.key_for(Act::SendQuit),
                    self.key_for(Act::Quit),
                );
            }
            Act::SendQuit => {
                if self.all_notes() > 0 {
                    self.send_notes(None);
                }
                // Not if they could not go: the message says why.
                return self.all_notes() == 0;
            }
            Act::QuitNow => return true,
            Act::Down => self.move_lines(n),
            Act::Up => self.move_lines(-n),
            Act::ScrollDown => self.scroll(n),
            Act::ScrollUp => self.scroll(-n),
            Act::PageDown => self.drag(n * page),
            Act::PageUp => self.drag(-n * page),
            Act::HalfDown => self.drag(n * half),
            Act::HalfUp => self.drag(-n * half),
            Act::Top | Act::Bottom => {
                let top = act == Act::Top;
                self.top = if top { 0 } else { self.doc.lines.len() };
                self.clamp();
                let skip = |i: usize| self.no_rest(i);
                let len = self.doc.lines.len();
                let line = if top {
                    (0..len).find(|&i| !skip(i))
                } else {
                    (0..len).rev().find(|&i| !skip(i))
                };
                let line = line.unwrap_or(0);
                self.go((line, cursor::first_char(&self.doc, line)));
            }
            Act::Left | Act::Right => {
                let by = if act == Act::Left { -n } else { n };
                let col = cursor::step(&self.doc, self.caret, by);
                self.go((self.caret.0, col));
            }
            Act::WordFwd
            | Act::BigWordFwd
            | Act::WordEnd
            | Act::BigWordEnd
            | Act::WordBack
            | Act::BigWordBack => {
                let big = matches!(act, Act::BigWordFwd | Act::BigWordEnd | Act::BigWordBack);
                let skip = |i: usize| self.no_rest(i);
                let mut at = self.caret;
                for _ in 0..n {
                    at = match act {
                        Act::WordFwd | Act::BigWordFwd => cursor::word(&self.doc, at, big, &skip),
                        Act::WordEnd | Act::BigWordEnd => {
                            cursor::word_end(&self.doc, at, big, &skip)
                        }
                        _ => cursor::word_back(&self.doc, at, big, &skip),
                    };
                }
                self.go(at);
            }
            Act::LineStart => self.go((self.caret.0, 0)),
            Act::FirstChar => self.go((self.caret.0, cursor::first_char(&self.doc, self.caret.0))),
            Act::LineEnd => {
                self.go((self.caret.0, cursor::line_end(&self.doc, self.caret.0)));
                // As in vim, going up and down keeps to the lines' ends.
                self.want = usize::MAX;
            }
            Act::ParaFwd | Act::ParaBack => {
                let skip = |i: usize| self.no_rest(i);
                let mut at = self.caret;
                for _ in 0..n {
                    at = cursor::paragraph(&self.doc, at.0, act == Act::ParaFwd, &skip);
                }
                self.go(at);
            }
            Act::FindFwd | Act::FindBack | Act::TillFwd | Act::TillBack => {
                let fwd = matches!(act, Act::FindFwd | Act::TillFwd);
                let till = matches!(act, Act::TillFwd | Act::TillBack);
                self.awaiting = Some((fwd, till));
                self.count = (n > 1).then_some(n as usize);
                self.pending = match act {
                    Act::FindFwd => "f",
                    Act::FindBack => "F",
                    Act::TillFwd => "t",
                    _ => "T",
                }
                .into();
            }
            Act::FindAgain | Act::FindAgainBack => {
                if let Some((c, fwd, till)) = self.last_find {
                    let fwd = fwd == (act == Act::FindAgain);
                    self.find_char(c, fwd, till, n as usize);
                }
            }
            Act::Find => {
                self.typing = true;
                self.query.clear();
            }
            Act::Next => self.search(1),
            Act::Prev => self.search(-1),
            Act::Help => self.help = true,
            Act::Escape => {
                self.hl = false;
                self.matched = None;
                self.sel = None;
                self.block = None;
                self.visual = None;
            }
            Act::Visual | Act::VisualLine => self.visual(act == Act::VisualLine),
            Act::SelectMatch => self.select_match(),
            Act::Yank => {
                self.sync_visual();
                if self.picked().is_some() {
                    self.copy(b);
                    // As vim, back to where the copied text starts.
                    match self.visual.take() {
                        Some((false, a)) => self.go(a.min(self.caret)),
                        Some((true, a)) => {
                            let line = a.0.min(self.caret.0);
                            self.go((line, cursor::snap(&self.doc, line, self.caret.1)));
                        }
                        None => {}
                    }
                    self.sel = None;
                } else {
                    // With nothing selected, y waits for a motion.
                    self.op = Some(Op {
                        act: Act::Yank,
                        from: self.caret,
                        object: None,
                    });
                    self.pending.push('y');
                    if n > 1 {
                        self.count = Some(n as usize);
                    }
                }
            }
            Act::Redraw => {
                self.reload(b);
                self.clear(b);
            }
            Act::Reload => self.reload(b),
            Act::Source => self.toggle_source(b),
            Act::View => match self.picture_near() {
                Some(p) => {
                    self.open_viewer(&p, None, b);
                }
                None => self.message = "no diagram or picture to show".into(),
            },
            Act::Centre => {
                self.gfx.centre = !self.gfx.centre;
                self.relayout(b);
                self.drawn_top = None;
                self.clear(b);
            }
            Act::List => {
                // On the file shown before, so Tab Enter goes back to it.
                let len = self.files.len();
                self.list = Some(if self.prev != self.cur && self.prev < len {
                    self.prev
                } else {
                    (self.cur + 1) % len
                });
                self.sel = None;
                self.block = None;
            }
            Act::PrevFile | Act::NextFile => {
                let len = self.files.len();
                let step = if act == Act::NextFile {
                    n as usize
                } else {
                    len - n as usize % len
                };
                self.switch((self.cur + step) % len, b);
            }
            Act::Close => return self.close(self.cur, b),
            Act::Pop => return self.pop(self.cur, b),
            Act::Annotate => {
                self.sync_visual();
                // On an annotation, with nothing selected, it is edited.
                if self.picked().is_none()
                    && let Some(k) = self.note_at_caret()
                {
                    self.edit_note(k);
                    return false;
                }
                // With nothing selected, the word under the cursor.
                if self.picked().is_none()
                    && let Some((s, e)) = cursor::word_at(&self.doc, self.caret)
                {
                    let i = self.caret.0;
                    self.visual = Some((false, (i, s)));
                    self.sel = Some(((i, s), (i, e)));
                }
                self.annotate();
                self.visual = None;
            }
            Act::Notes => self.toggle_notes(),
            Act::Send => self.send_notes(None),
            Act::CopyNotes => self.copy_notes(b),
            Act::DeleteNotes => self.delete_notes(Some(self.cur)),
            Act::DeleteAllNotes => self.delete_notes(None),
            Act::UndoDelete => self.undo_delete(true),
            Act::RedoDelete => self.undo_delete(false),
            Act::Reviewed => self.send_notes(Some(self.cur)),
            Act::NextChange => self.goto_change(true),
            Act::PrevChange => self.goto_change(false),
            Act::Changes => {
                self.show_changes = !self.show_changes;
                self.announce = self.show_changes;
                self.relayout(b);
                if !self.show_changes {
                    self.message =
                        format!("changes hidden; {} shows them", self.key_for(Act::Changes));
                }
            }
            Act::Flip => {
                if !self.base.lines.iter().any(|l| l.flip) {
                    self.message = "no picture or diagram changed".into();
                } else {
                    self.pics_before = !self.pics_before;
                    self.relayout(b);
                    self.message = if self.pics_before {
                        "changed pictures as they were"
                    } else {
                        "changed pictures as they are"
                    }
                    .into();
                }
            }
            Act::MarkRead => {
                self.mark_read(self.cur);
                self.relayout(b);
                self.message = "marked as read: changes from now on are shown".into();
            }
            _ => {}
        }
        self.clamp();
        false
    }
}

/// Comments: bands under the text they are about, until sent.
impl Pager {
    /// Lays the comment bands into the page and finds the commented text.
    fn apply_notes(&mut self) {
        // Where the cursor is, without the bands: in one, or on a line of
        // the page itself; it stays there as bands come and go.
        let (line, col) = self.caret;
        let above: usize = self
            .bands
            .iter()
            .filter(|&&(s, n, _)| s + n <= line)
            .map(|&(_, n, _)| n)
            .sum();
        let in_band = self
            .bands
            .iter()
            .find(|&&(s, n, _)| (s..s + n).contains(&line))
            .map(|&(s, _, k)| (k, line - s));
        let base_line = match in_band {
            // Under the line the band is for.
            Some((_, off)) => (line - off - above).saturating_sub(1),
            None => line - above,
        };
        self.place_notes();
        let to = match in_band.and_then(|(k, off)| {
            let &(s, n, _) = self.bands.iter().find(|b| b.2 == k)?;
            Some(s + off.min(n - 1))
        }) {
            Some(l) => l,
            None => {
                // Down past every band that starts above it.
                let mut starts: Vec<_> = self.bands.iter().map(|&(s, n, _)| (s, n)).collect();
                starts.sort_unstable();
                let mut d = base_line;
                for (s, n) in starts {
                    if s > d {
                        break;
                    }
                    d += n;
                }
                d
            }
        };
        let last = self.doc.lines.len().saturating_sub(1);
        self.caret = (to.min(last), col);
    }

    /// Puts the bands into the page, as `apply_notes`.
    fn place_notes(&mut self) {
        let mut doc = self.base.clone();
        self.bands.clear();
        self.band_rows.clear();
        self.noted.clear();
        self.noted_by.clear();
        if !self.notes.is_empty() {
            let starts = if self.source {
                block_starts(&self.src)
            } else {
                Vec::new()
            };
            let (base, source) = (&self.base, self.source);
            let block_of = |i: usize| {
                let src = base.lines.get(i).map_or(0, |l| l.src);
                if source {
                    starts.iter().rposition(|&s| s <= src).unwrap_or(0)
                } else {
                    src
                }
            };
            let spots: Vec<_> = self
                .notes
                .iter()
                .map(|n| notes::locate(base, n, &block_of))
                .collect();
            // Numbered down the page, the same on the text and its band.
            let mut order: Vec<usize> = (0..spots.len()).collect();
            order.sort_by_key(|&k| (spots[k].after, spots[k].quote.map(|q| q.0), k));
            let mut num = vec![0; spots.len()];
            for (n, &k) in order.iter().enumerate() {
                num[k] = n + 1;
            }
            let label = |k: usize| notes::sup(num[k]);
            let editing = self.edit.as_ref().map(|e| e.note);
            let hint = editing.map_or_else(String::new, |k| {
                self.edit_hint(
                    self.cols
                        .saturating_sub(width(&cells(&label(k), &Style::default())) + 1),
                )
            });
            let mut ins = Vec::new();
            let mut which = Vec::new();
            let mut rows_of = Vec::new();
            // In number order, so bands under the same line follow it too.
            for &k in &order {
                let spot = &spots[k];
                if !self.show_notes && editing != Some(k) {
                    continue;
                }
                let (text, cursor) = match &self.edit {
                    Some(e) if e.note == k => (e.buf.as_str(), Some(e.at)),
                    _ => (self.notes[k].text.as_str(), None),
                };
                let src = base.lines.get(spot.after).map_or(0, |l| l.src);
                let (lines, rows) =
                    notes::band_rows(text, &label(k), self.cols.max(1), cursor, src, &hint);
                ins.push((spot.after, lines));
                rows_of.push(rows);
                which.push(k);
            }
            let lens: Vec<usize> = ins.iter().map(|(_, l)| l.len()).collect();
            let (starts, shift) = notes::insert(&mut doc, ins);
            let mv = |l: usize| shift.get(l).copied().unwrap_or(l);
            self.bands = which
                .iter()
                .enumerate()
                .map(|(j, &k)| (starts[j], lens[j], k))
                .collect();
            self.band_rows = rows_of;
            self.noted_by = spots
                .iter()
                .enumerate()
                .flat_map(|(k, s)| std::iter::repeat_n(k, s.parts.len()))
                .collect();
            self.noted = spots
                .iter()
                .flat_map(|s| &s.parts)
                .map(|&(a, e)| ((mv(a.0), a.1), (mv(e.0), e.1)))
                .collect();
            // Each shown band's number in front of its text, rightmost
            // first; what it pushes along moves with it.
            let mut todo: Vec<_> = which
                .iter()
                .filter_map(|&k| {
                    let (a, e) = spots[k].quote?;
                    Some(((mv(a.0), a.1), (mv(e.0), e.1), k))
                })
                .collect();
            todo.sort_by_key(|&(a, _, _)| std::cmp::Reverse(a));
            for j in 0..todo.len() {
                let (a, e, k) = todo[j];
                let Some((l, c, by)) = notes::tag(&mut doc, a, e, &label(k), self.cols.max(1))
                else {
                    continue;
                };
                let rest = todo[j + 1..].iter_mut().flat_map(|(a, e, _)| [a, e]);
                let noted = self.noted.iter_mut().flat_map(|(s, e)| [s, e]);
                for p in noted.chain(rest) {
                    if p.0 == l && p.1 >= c {
                        p.1 += by;
                    }
                }
            }
            self.change_at = self.changes.iter().map(|&l| mv(l)).collect();
        } else {
            self.change_at = self.changes.clone();
        }
        self.doc = doc;
    }

    /// How the page key for `act` is shown, for messages.
    fn key_for(&self, act: Act) -> String {
        self.keys
            .page
            .first(act)
            .unwrap_or_else(|| "its key".into())
    }

    /// Where the caret is while writing an annotation, as (line, column).
    fn writing_at(&self) -> Option<(usize, usize)> {
        self.edit.as_ref()?;
        self.doc.lines.iter().enumerate().find_map(|(i, l)| {
            let mut col = 0;
            for c in &l.cells {
                if c.st.cursor {
                    return Some((i, col));
                }
                col += c.w;
            }
            None
        })
    }

    /// How to see the keys, longest first, as the help key is bound.
    fn help_hints(&self) -> Vec<String> {
        self.keys.edit.first(Act::Help).map_or_else(Vec::new, |k| {
            let k = crate::layout::key(&k);
            vec![format!("{k} all keys"), format!("{k} keys")]
        })
    }

    /// While writing an annotation, how to finish it, and how to start a
    /// line; longest first.
    fn writing_hints(&self) -> Vec<String> {
        let k = |a| self.keys.edit.first(a).map(|k| crate::layout::key(&k));
        let (Some(save), line) = (k(Act::Save), k(Act::Newline)) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        if let Some(l) = line {
            out.push(format!("{save} keep · {l} new line"));
        }
        out.push(format!("{save} keep"));
        out
    }

    /// The hint in an empty band, with the keys in force: the longest that
    /// fits in `w` cells, dropping words, then a new line, which shows
    /// itself, then the help key, and keeping how to finish.
    fn edit_hint(&self, w: usize) -> String {
        let k = |a| self.keys.edit.first(a).map(|k| crate::layout::key(&k));
        let (save, line, help) = (k(Act::Save), k(Act::Newline), k(Act::Help));
        let tries: Vec<Vec<Option<String>>> = vec![
            vec![
                save.as_ref().map(|s| format!("{s} keep")),
                line.as_ref().map(|l| format!("{l} new line")),
                help.as_ref().map(|h| format!("{h} all keys")),
            ],
            vec![
                save.as_ref().map(|s| format!("{s} keep")),
                line.as_ref().map(|l| format!("{l} new line")),
                help.as_ref().map(|h| format!("{h} keys")),
            ],
            vec![
                save.as_ref().map(|s| format!("{s} keep")),
                help.as_ref().map(|h| format!("{h} keys")),
            ],
            vec![save.as_ref().map(|s| format!("{s} keep"))],
        ];
        let tries: Vec<String> = tries
            .into_iter()
            .map(|t| {
                format!(
                    " {}",
                    t.into_iter().flatten().collect::<Vec<_>>().join(" · ")
                )
            })
            .collect();
        let fits = |t: &String| width(&crate::layout::hint_cells(t, &Style::default())) <= w;
        tries
            .iter()
            .find(|t| fits(t))
            .or(tries.last())
            .cloned()
            .unwrap_or_default()
    }

    /// The Markdown block of page line `i`, in either view.
    fn block_at(&self, i: usize) -> usize {
        let src = self.doc.lines.get(i).map_or(0, |l| l.src);
        if self.source {
            block_starts(&self.src)
                .iter()
                .rposition(|&s| s <= src)
                .unwrap_or(0)
        } else {
            src
        }
    }

    /// Opens a band under the selection for a new comment.
    fn annotate(&mut self) {
        let Some(p) = self.picked() else {
            self.message = format!(
                "select some text, then press {} to annotate it",
                self.key_for(Act::Annotate)
            );
            return;
        };
        let quote = self.selected_text();
        if quote.trim().is_empty() {
            self.message = "nothing to annotate there".into();
            return;
        }
        let end = match p {
            Picked::Flow(_, e) | Picked::Cell { e, .. } => e.0,
            Picked::Cells { t, rows, .. } => {
                let tb = &self.doc.tables[t];
                tb.line + tb.rows[rows.1].0
            }
        };
        let block = self.block_at(end);
        // Where it starts, to tell it from the same words before it.
        let start = match p {
            Picked::Flow(s, _) | Picked::Cell { s, .. } => s,
            Picked::Cells { t, rows, cols } => {
                let tb = &self.doc.tables[t];
                (tb.line + tb.rows[rows.0].0, tb.cols[cols.0].0)
            }
        };
        let nth = notes::nth(&self.doc, &quote, start, block, &|i| self.block_at(i));
        self.notes.push(Note {
            quote,
            text: String::new(),
            block,
            nth,
        });
        self.sel = None;
        self.block = None;
        self.edit = Some(Edit {
            note: self.notes.len() - 1,
            buf: String::new(),
            at: 0,
        });
        self.apply_notes();
        self.reveal_edit();
    }

    /// Edits note `k` again.
    fn edit_note(&mut self, k: usize) {
        let buf = self.notes[k].text.clone();
        let at = buf.chars().count();
        self.snapshot(k, buf.clone(), at);
        self.edit = Some(Edit { note: k, buf, at });
        self.apply_notes();
        self.reveal_edit();
    }

    /// The note whose band holds the cursor, and the character of it the
    /// cursor is on.
    fn band_spot(&self) -> Option<(usize, usize)> {
        let (l, c) = self.caret;
        let j = self
            .bands
            .iter()
            .position(|&(s, n, _)| (s..s + n).contains(&l))?;
        let (s, _, k) = self.bands[j];
        let r = self.band_rows.get(j)?.get(l - s)?;
        let at = r
            .cols
            .iter()
            .rev()
            .find(|&&(col, _)| col <= c)
            .or(r.cols.first())
            .map_or(r.start, |&(_, i)| i);
        Some((k, at))
    }

    /// Puts the cursor on character `at` of note `k`'s band; past the end,
    /// on the last one, as vim keeps it in normal mode.
    fn go_band(&mut self, k: usize, at: usize) {
        let Some(j) = self.bands.iter().position(|b| b.2 == k) else {
            return;
        };
        let (s, _, _) = self.bands[j];
        let rows = &self.band_rows[j];
        let ri = rows.iter().rposition(|r| r.start <= at).unwrap_or(0);
        let Some(r) = rows.get(ri) else { return };
        let col = r
            .cols
            .iter()
            .find(|&&(_, i)| i >= at)
            .or(r.cols.last())
            .map_or(r.lead, |&(c, _)| c);
        self.caret = (s + ri, col);
        self.want = col;
        self.follow();
    }

    /// Where `pos` is in note `k`'s text, if on its band; before the band
    /// is its start, after it its end.
    fn band_index(&self, k: usize, pos: (usize, usize)) -> Option<usize> {
        let j = self.bands.iter().position(|b| b.2 == k)?;
        let (s, n, _) = self.bands[j];
        let len = self.notes[k].text.chars().count();
        if pos.0 < s {
            return Some(0);
        }
        if pos.0 >= s + n {
            return Some(len);
        }
        let r = self.band_rows.get(j)?.get(pos.0 - s)?;
        Some(
            r.cols
                .iter()
                .rev()
                .find(|&&(col, _)| col <= pos.1)
                .or(r.cols.first())
                .map_or(r.start, |&(_, i)| i),
        )
    }

    /// On a band, the cursor stays on the text, not on its number or the
    /// space before it.
    fn onto_band_text(&mut self) {
        let (l, c) = self.caret;
        let Some(j) = self
            .bands
            .iter()
            .position(|&(s, n, _)| (s..s + n).contains(&l))
        else {
            return;
        };
        let Some(r) = self
            .band_rows
            .get(j)
            .and_then(|rows| rows.get(l - self.bands[j].0))
        else {
            return;
        };
        // An empty line has no text yet: the cursor is where it would start.
        let first = r.cols.first().map_or(r.lead, |&(col, _)| col);
        let last = r.cols.last().map_or(r.lead, |&(col, _)| col);
        self.caret.1 = c.clamp(first, last.max(first));
    }

    /// Remembers note `k`'s text before a change, for u.
    fn snapshot(&mut self, k: usize, text: String, at: usize) {
        let (back, fwd) = self.undo.entry(k).or_default();
        back.push((text, at));
        fwd.clear();
    }

    /// Note `k` now says `text`, the cursor on its character `at`.
    fn set_note(&mut self, k: usize, text: String, at: usize) {
        self.notes[k].text = text;
        self.apply_notes();
        self.go_band(k, at);
    }

    /// Starts writing in note `k`, its text now `buf`, at `at`; `was` is
    /// its text before, for u.
    fn insert_in(&mut self, k: usize, buf: String, at: usize, was: String, from: usize) {
        self.snapshot(k, was, from);
        self.edit = Some(Edit { note: k, buf, at });
        self.apply_notes();
        self.reveal_edit();
    }

    /// Puts `text` on the clipboard too, so it pastes anywhere.
    fn clip(b: &mut Vec<u8>, text: &str) {
        let data = base64::engine::general_purpose::STANDARD.encode(text);
        let _ = write!(b, "\x1b]52;c;{data}\x1b\\");
    }

    /// d, c or y on characters lo..hi of note `k`.
    fn band_op(&mut self, act: Act, k: usize, lo: usize, hi: usize, lines: bool, b: &mut Vec<u8>) {
        let text = self.notes[k].text.clone();
        let cs: Vec<char> = text.chars().collect();
        let (lo, hi) = (lo.min(cs.len()), hi.min(cs.len()));
        let taken: String = cs[lo..hi].iter().collect();
        let kept = if lines {
            taken.trim_matches('\n').to_string()
        } else {
            taken.clone()
        };
        if !kept.is_empty() || lines {
            // Only a copy goes to the clipboard; what is deleted stays in
            // mog, for p, as vim keeps it.
            if act == Act::Yank {
                Self::clip(b, &kept);
            }
            self.register = (kept, lines);
        }
        let rest: String = cs[..lo].iter().chain(&cs[hi..]).collect();
        match act {
            Act::Yank => self.go_band(k, lo),
            Act::Delete => {
                self.snapshot(k, text, lo);
                let at = if lines {
                    let rc: Vec<char> = rest.chars().collect();
                    bandtext::first_char(&rc, lo.min(rc.len()))
                } else {
                    lo
                };
                self.set_note(k, rest, at);
            }
            _ => self.insert_in(k, rest, lo, text, lo),
        }
    }

    /// An operator, from where it started to where its motion `m` went.
    fn apply_motion(&mut self, op: Op, m: Act, b: &mut Vec<u8>) {
        let to = self.caret;
        let lines = matches!(m, Act::Down | Act::Up | Act::Top | Act::Bottom);
        let fwd_find = |again: bool| self.last_find.is_some_and(|f| f.1 == again);
        let inclusive = matches!(
            m,
            Act::WordEnd | Act::BigWordEnd | Act::LineEnd | Act::FindFwd | Act::TillFwd
        ) || (m == Act::FindAgain && fwd_find(true))
            || (m == Act::FindAgainBack && fwd_find(false));
        let on_band = self
            .bands
            .iter()
            .find(|&&(s, n, _)| (s..s + n).contains(&op.from.0))
            .map(|b| b.2);
        if let Some(k) = on_band {
            let (Some(a), Some(z)) = (self.band_index(k, op.from), self.band_index(k, to)) else {
                return;
            };
            let cs: Vec<char> = self.notes[k].text.chars().collect();
            let (mut lo, mut hi) = (a.min(z), a.max(z));
            if lines {
                lo = bandtext::line_start(&cs, lo);
                hi = bandtext::line_end(&cs, hi);
                if op.act != Act::Change {
                    if hi < cs.len() {
                        hi += 1;
                    } else {
                        lo = lo.saturating_sub(1);
                    }
                }
            } else if op.act == Act::Change && matches!(m, Act::WordFwd | Act::BigWordFwd) {
                // cw changes to the word's end, as vim does.
                let big = m == Act::BigWordFwd;
                hi = bandtext::word(&cs, lo, true, big).map_or(hi, |w| w.1);
            } else if inclusive {
                hi = (hi + 1).min(cs.len());
            }
            self.band_op(op.act, k, lo, hi, lines && op.act != Act::Change, b);
            return;
        }
        if op.act != Act::Yank {
            return;
        }
        // On the page, y copies from where it started to where it went.
        let (lo, mut hi) = (op.from.min(to), op.from.max(to));
        if lines {
            self.page_yank((lo.0, 0), (hi.0, usize::MAX), true, b);
        } else {
            if !inclusive && hi > lo {
                hi = if hi.1 > 0 {
                    (hi.0, cursor::step(&self.doc, hi, -1))
                } else {
                    (hi.0 - 1, usize::MAX)
                };
            }
            self.page_yank(lo, hi, false, b);
        }
    }

    /// Copies the page from `lo` to `hi`, both included; the cursor goes to
    /// where it starts.
    fn page_yank(&mut self, lo: (usize, usize), hi: (usize, usize), lines: bool, b: &mut Vec<u8>) {
        let was = self.visual;
        self.visual = Some((lines, lo));
        self.sel = Some((lo, hi));
        self.copy(b);
        self.register.1 = lines;
        self.visual = was;
        self.sel = None;
        self.go(lo);
    }

    /// dd, cc or yy: `n` whole lines.
    fn apply_lines(&mut self, op: Op, n: usize, b: &mut Vec<u8>) {
        if let Some((k, at)) = self.band_spot() {
            let cs: Vec<char> = self.notes[k].text.chars().collect();
            let (lo, hi) = if op.act == Act::Change {
                // The lines' text; the line itself stays, to write on.
                let (_, e) = bandtext::lines(&cs, at, n);
                let e = if e > 0 && cs.get(e - 1) == Some(&'\n') {
                    e - 1
                } else {
                    e
                };
                (bandtext::line_start(&cs, at), e)
            } else {
                bandtext::lines(&cs, at, n)
            };
            self.band_op(op.act, k, lo, hi, op.act != Act::Change, b);
        } else if op.act == Act::Yank {
            let l = self.caret.0;
            let last = self.doc.lines.len().saturating_sub(1);
            self.page_yank((l, 0), ((l + n - 1).min(last), usize::MAX), true, b);
        }
    }

    /// diw, caw, yiw and the like: a word around the cursor.
    fn apply_object(&mut self, op: Op, inner: bool, big: bool, b: &mut Vec<u8>) {
        if let Some((k, at)) = self.band_spot() {
            let cs: Vec<char> = self.notes[k].text.chars().collect();
            if let Some((lo, hi)) = bandtext::word(&cs, at, inner, big) {
                self.band_op(op.act, k, lo, hi, false, b);
            }
        } else if op.act == Act::Yank
            && let Some((s, e)) = cursor::word_at(&self.doc, self.caret)
        {
            let l = self.caret.0;
            self.page_yank((l, s), (l, e), false, b);
        }
    }

    /// One of vim's commands on note `k`'s band, the cursor on its
    /// character `at`, `n` times where that means anything.
    fn band_command(&mut self, act: Act, k: usize, at: usize, n: usize, b: &mut Vec<u8>) {
        let text = self.notes[k].text.clone();
        let cs: Vec<char> = text.chars().collect();
        let (ls, le) = (bandtext::line_start(&cs, at), bandtext::line_end(&cs, at));
        match act {
            Act::Delete | Act::Change => {
                self.op = Some(Op {
                    act,
                    from: self.caret,
                    object: None,
                });
                self.pending
                    .push(if act == Act::Delete { 'd' } else { 'c' });
                if n > 1 {
                    self.count = Some(n);
                }
            }
            // As vim, only if there are n characters to replace.
            Act::Replace if at + n <= le => {
                self.replacing = Some(n);
                self.pending.push('r');
            }
            Act::DeleteChar if at < le => {
                self.band_op(Act::Delete, k, at, (at + n).min(le), false, b);
            }
            Act::DeleteCharBack if at > ls => {
                self.band_op(Act::Delete, k, at.saturating_sub(n).max(ls), at, false, b);
            }
            Act::DeleteToEnd => self.band_op(Act::Delete, k, at, le, false, b),
            Act::ChangeToEnd => self.band_op(Act::Change, k, at, le, false, b),
            Act::Put | Act::PutBefore => {
                let (r, lines) = self.register.clone();
                if r.is_empty() && !lines {
                    return;
                }
                let r = r.repeat(n);
                let rn = r.chars().count();
                let (pos, put, cur) = match (lines, act == Act::Put) {
                    (true, true) => (le, format!("\n{r}"), le + 1),
                    (true, false) => (ls, format!("{r}\n"), ls),
                    (false, true) => {
                        let p = if at < le { at + 1 } else { at };
                        (p, r, p + rn.saturating_sub(1))
                    }
                    (false, false) => (at, r, at + rn.saturating_sub(1)),
                };
                let mut new: Vec<char> = cs.clone();
                new.splice(pos..pos, put.chars());
                self.snapshot(k, text, at);
                self.set_note(k, new.into_iter().collect(), cur);
            }
            Act::Undo | Act::Redo => {
                let (back, fwd) = self.undo.entry(k).or_default();
                let (from, to) = if act == Act::Undo {
                    (back, fwd)
                } else {
                    (fwd, back)
                };
                match from.pop() {
                    Some((t, a)) => {
                        to.push((text, at));
                        self.set_note(k, t, a);
                    }
                    None => {
                        self.message = if act == Act::Undo {
                            "already at the oldest change".into()
                        } else {
                            "already at the newest change".into()
                        }
                    }
                }
            }
            Act::InsertHere => self.insert_in(k, text.clone(), at, text, at),
            Act::AppendHere => {
                let a = if at < le { at + 1 } else { at };
                self.insert_in(k, text.clone(), a, text, at);
            }
            Act::InsertStart => {
                let a = bandtext::first_char(&cs, at);
                self.insert_in(k, text.clone(), a, text, at);
            }
            Act::AppendEnd => self.insert_in(k, text.clone(), le, text, at),
            Act::OpenBelow | Act::OpenAbove => {
                let pos = if act == Act::OpenBelow { le } else { ls };
                let mut new = cs.clone();
                new.insert(pos, '\n');
                let a = if act == Act::OpenBelow { pos + 1 } else { pos };
                self.insert_in(k, new.into_iter().collect(), a, text, at);
            }
            _ => {}
        }
    }

    /// Drops annotations left empty, once the cursor is off their band.
    fn prune_empty(&mut self) {
        if self.edit.is_some() {
            return;
        }
        let here = self.band_spot().map(|s| s.0);
        let empty: Vec<usize> = (0..self.notes.len())
            .filter(|&k| Some(k) != here && self.notes[k].text.trim().is_empty())
            .collect();
        if empty.is_empty() {
            return;
        }
        let mut gone = Vec::new();
        for &k in empty.iter().rev() {
            let words = self.last_words(k);
            let note = self.notes.remove(k);
            if let Some(text) = words {
                gone.push((k, Note { text, ..note }));
            }
        }
        gone.reverse();
        self.undo.clear();
        self.apply_notes();
        self.emptied(gone);
    }

    /// What note `k` said last before it was emptied, if anything.
    fn last_words(&self, k: usize) -> Option<String> {
        let said = |t: &String| !t.trim().is_empty();
        Some(&self.notes[k].text)
            .filter(|t| said(t))
            .or_else(|| {
                self.undo
                    .get(&k)
                    .and_then(|(back, _)| back.iter().rev().map(|(t, _)| t).find(|t| said(t)))
            })
            .cloned()
    }

    /// Annotations emptied and dropped, so u brings them back.
    fn emptied(&mut self, gone: Vec<(usize, Note)>) {
        if gone.is_empty() {
            return;
        }
        let n = gone.len();
        self.deleted.push(vec![(self.file_id(self.cur), gone)]);
        self.restored.clear();
        self.message = format!(
            "annotation{} deleted; {} brings {} back",
            if n == 1 { "" } else { "s" },
            self.key_for(Act::UndoDelete),
            if n == 1 { "it" } else { "them" }
        );
    }

    /// The annotation under the cursor: on its band, or on its text.
    fn note_at_caret(&self) -> Option<usize> {
        let (l, c) = self.caret;
        if let Some(&(_, _, k)) = self
            .bands
            .iter()
            .find(|&&(s, n, _)| (s..s + n).contains(&l))
        {
            return Some(k);
        }
        self.noted
            .iter()
            .position(|&(a, e)| a <= (l, c) && (l, c) <= e)
            .map(|j| self.noted_by[j])
    }

    /// Scrolls the band being edited into view.
    fn reveal_edit(&mut self) {
        let Some(k) = self.edit.as_ref().map(|e| e.note) else {
            return;
        };
        if let Some(&(start, len, _)) = self.bands.iter().find(|b| b.2 == k) {
            let last = start + len - 1;
            if last >= self.top + self.body() {
                self.top = last + 1 - self.body();
            }
            if start < self.top {
                self.top = start;
            }
        }
    }

    /// Keeps the comment being written; an empty one is dropped.
    fn finish_edit(&mut self) {
        let Some(e) = self.edit.take() else {
            return;
        };
        let text = e.buf.trim_end().to_string();
        if text.trim().is_empty() {
            let words = self.last_words(e.note);
            let note = self.notes.remove(e.note);
            self.undo.clear();
            self.apply_notes();
            if let Some(text) = words {
                self.emptied(vec![(e.note, Note { text, ..note })]);
            }
        } else {
            self.notes[e.note].text = text;
            // Back in normal mode on the band, on what was written last.
            self.apply_notes();
            self.go_band(e.note, e.at.saturating_sub(1));
            let n = self.all_notes();
            self.message = format!(
                "{n} annotation{} ready; {} pastes {} into the agent's pane",
                if n == 1 { "" } else { "s" },
                self.key_for(Act::Send),
                if n == 1 { "it" } else { "them" }
            );
        }
    }

    /// File `i` as deletions remember it, which survives files closing.
    fn file_id(&self, i: usize) -> (Option<PathBuf>, String) {
        let e = &self.files[i];
        (e.key.clone(), e.name.clone())
    }

    /// File `i`'s annotations, wherever they are kept.
    fn notes_of(&mut self, i: usize) -> &mut Vec<Note> {
        if i == self.cur {
            &mut self.notes
        } else {
            &mut self.files[i].notes
        }
    }

    /// Deletes the annotations of file `only`, or of every file; u brings
    /// them back.
    fn delete_notes(&mut self, only: Option<usize>) {
        if self.edit.is_some() {
            return;
        }
        let mut gone: Deleted = Vec::new();
        for i in 0..self.files.len() {
            if only.is_some_and(|o| o != i) || self.notes_of(i).is_empty() {
                continue;
            }
            let notes = std::mem::take(self.notes_of(i));
            gone.push((self.file_id(i), notes.into_iter().enumerate().collect()));
        }
        if gone.is_empty() {
            self.message = match only {
                Some(_) => "no annotations in this file to delete".into(),
                None => "no annotations to delete".into(),
            };
            return;
        }
        let n: usize = gone.iter().map(|g| g.1.len()).sum();
        let files = gone.len();
        self.deleted.push(gone);
        self.restored.clear();
        self.undo.clear();
        self.apply_notes();
        self.message = format!(
            "deleted {n} annotation{}{}; {} brings {} back",
            if n == 1 { "" } else { "s" },
            if only.is_none() && files > 1 {
                format!(" from {files} files")
            } else {
                String::new()
            },
            self.key_for(Act::UndoDelete),
            if n == 1 { "it" } else { "them" }
        );
    }

    /// Brings back the annotations deleted last, or with `back` false,
    /// deletes again those brought back last.
    fn undo_delete(&mut self, back: bool) {
        if self.edit.is_some() {
            return;
        }
        let Some(batch) = (if back {
            &mut self.deleted
        } else {
            &mut self.restored
        })
        .pop() else {
            self.message = if back {
                "no deleted annotations to bring back".into()
            } else {
                "nothing to delete again".into()
            };
            return;
        };
        let mut done: Deleted = Vec::new();
        let mut n = 0;
        for (id, notes) in batch {
            // A file closed since keeps its annotations gone.
            let Some(i) = (0..self.files.len()).find(|&i| self.file_id(i) == id) else {
                continue;
            };
            let list = self.notes_of(i);
            let mut moved = Vec::new();
            if back {
                for (at, note) in notes {
                    let at = at.min(list.len());
                    list.insert(at, note.clone());
                    moved.push((at, note));
                }
            } else {
                for (at, note) in notes.into_iter().rev() {
                    if list.get(at) == Some(&note) {
                        list.remove(at);
                        moved.push((at, note));
                    }
                }
                moved.reverse();
            }
            n += moved.len();
            done.push((id, moved));
        }
        if n == 0 {
            self.message = "nothing to bring back: their files are closed".into();
            return;
        }
        if back {
            self.restored.push(done);
        } else {
            self.deleted.push(done);
        }
        self.undo.clear();
        self.apply_notes();
        let s = if n == 1 { "" } else { "s" };
        self.message = if back {
            format!(
                "brought back {n} annotation{s}; {} deletes {} again",
                self.key_for(Act::RedoDelete),
                if n == 1 { "it" } else { "them" }
            )
        } else {
            format!("deleted {n} annotation{s} again")
        };
    }

    /// Comments in every open file.
    fn all_notes(&self) -> usize {
        self.notes.len() + self.files.iter().map(|e| e.notes.len()).sum::<usize>()
    }

    /// Handles a key while a comment is being written.
    fn edit_key(&mut self, k: KeyInput) {
        let act = if self.pasting && k.key() == Key::Enter {
            Some(Act::Newline)
        } else {
            keys::dispatch(&mut self.keys.edit.map, k)
        };
        let Some(e) = self.edit.as_mut() else {
            return;
        };
        let byte = |s: &str, at: usize| s.char_indices().nth(at).map_or(s.len(), |(b, _)| b);
        let chars: Vec<char> = e.buf.chars().collect();
        let word = |c: char| c.is_alphanumeric() || c == '_';
        // A word back from `at`, and to the end of the next word.
        let back = |mut i: usize| {
            while i > 0 && !word(chars[i - 1]) {
                i -= 1;
            }
            while i > 0 && word(chars[i - 1]) {
                i -= 1;
            }
            i
        };
        let fwd = |mut i: usize| {
            while i < chars.len() && !word(chars[i]) {
                i += 1;
            }
            while i < chars.len() && word(chars[i]) {
                i += 1;
            }
            i
        };
        let line_start = |i: usize| {
            chars[..i]
                .iter()
                .rposition(|&c| c == '\n')
                .map_or(0, |p| p + 1)
        };
        let line_end = |i: usize| {
            chars[i..]
                .iter()
                .position(|&c| c == '\n')
                .map_or(chars.len(), |p| i + p)
        };
        // Deletes from..to.
        let cut = |e: &mut Edit, from: usize, to: usize| {
            if from < to {
                e.buf
                    .replace_range(byte(&e.buf, from)..byte(&e.buf, to), "");
                e.at = from;
            }
        };
        match act {
            Some(Act::WordBack) => e.at = back(e.at),
            Some(Act::WordFwd) => e.at = fwd(e.at),
            Some(Act::Up | Act::Down) => {
                let start = line_start(e.at);
                let col = e.at - start;
                if act == Some(Act::Up) && start > 0 {
                    let prev = line_start(start - 1);
                    e.at = prev + col.min(start - 1 - prev);
                } else if act == Some(Act::Down) {
                    let end = line_end(e.at);
                    if end < chars.len() {
                        let next = end + 1;
                        e.at = next + col.min(line_end(next) - next);
                    }
                }
            }
            Some(Act::DeleteWordBack) => cut(e, back(e.at), e.at),
            Some(Act::DeleteLineStart) => cut(e, line_start(e.at), e.at),
            Some(Act::DeleteLineEnd) => {
                // At a line's end, the line break.
                let end = line_end(e.at);
                let to = if end == e.at {
                    (end + 1).min(chars.len())
                } else {
                    end
                };
                cut(e, e.at, to);
            }
            Some(Act::Help) => {
                self.help = true;
                return;
            }
            Some(Act::Save) => return self.finish_edit(),
            Some(Act::Newline) => {
                e.buf.insert(byte(&e.buf, e.at), '\n');
                e.at += 1;
            }
            Some(Act::Left) => e.at = e.at.saturating_sub(1),
            Some(Act::Right) => e.at = (e.at + 1).min(chars.len()),
            Some(Act::LineStart) => {
                e.at = chars[..e.at]
                    .iter()
                    .rposition(|&c| c == '\n')
                    .map_or(0, |p| p + 1);
            }
            Some(Act::LineEnd) => {
                e.at = chars[e.at..]
                    .iter()
                    .position(|&c| c == '\n')
                    .map_or(chars.len(), |p| e.at + p);
            }
            Some(Act::DeleteBack) if e.at > 0 => {
                e.at -= 1;
                e.buf.remove(byte(&e.buf, e.at));
            }
            Some(Act::DeleteFwd) if e.at < chars.len() => {
                e.buf.remove(byte(&e.buf, e.at));
            }
            Some(_) => {}
            None => {
                if let Key::Char(c) = k.key()
                    && !k.mods().intersects(Mods::CTRL | Mods::ALT | Mods::SUPER)
                {
                    e.buf.insert(byte(&e.buf, e.at), c);
                    e.at += 1;
                }
            }
        }
        self.apply_notes();
        self.reveal_edit();
    }

    /// Shows or hides the bands; commented text stays tinted.
    fn toggle_notes(&mut self) {
        self.show_notes = !self.show_notes;
        self.apply_notes();
        let n = self.all_notes();
        let (add, show) = (self.key_for(Act::Annotate), self.key_for(Act::Notes));
        self.message = match (n, self.show_notes) {
            (0, _) => format!("no annotations yet: select text and press {add}"),
            (_, true) => "annotations shown".into(),
            (_, false) => format!(
                "{n} annotation{} hidden; {show} shows them",
                if n == 1 { "" } else { "s" }
            ),
        };
    }

    /// Pastes every open file's comments into the pane that showed the
    /// file, without submitting, and forgets them.
    /// Pastes the comments on every file, or on file `only`, into the
    /// panes that showed them. For `only`, with none, it says so: the
    /// review is done either way.
    /// Copies every file's annotations to the clipboard, as they would be
    /// pasted, for when there is no agent's pane to paste them into. They
    /// stay, to send or copy again.
    fn copy_notes(&mut self, b: &mut Vec<u8>) {
        if self.edit.is_some() {
            return;
        }
        let mut text = String::new();
        let (mut n, mut files) = (0, 0);
        for (i, e) in self.files.iter().enumerate() {
            let (src, notes) = if i == self.cur {
                (self.src.as_str(), self.notes.as_slice())
            } else {
                (e.src.as_str(), e.notes.as_slice())
            };
            if notes.is_empty() {
                continue;
            }
            let label = e
                .key
                .as_ref()
                .map_or(e.name.clone(), |p| p.display().to_string());
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&file_text(&label, src, notes));
            n += notes.len();
            files += 1;
        }
        if n == 0 {
            self.message = format!(
                "no annotations to copy: select text and press {}",
                self.key_for(Act::Annotate)
            );
            return;
        }
        let data = base64::engine::general_purpose::STANDARD.encode(&text);
        let _ = write!(b, "\x1b]52;c;{data}\x1b\\");
        self.message = format!(
            "copied {n} annotation{} from {files} file{} to the clipboard",
            if n == 1 { "" } else { "s" },
            if files == 1 { "" } else { "s" },
        );
    }

    fn send_notes(&mut self, only: Option<usize>) {
        if self.edit.is_some() {
            return;
        }
        // (file index, label, source, opener, notes)
        let mut files: Vec<Outgoing> = Vec::new();
        for (i, e) in self.files.iter().enumerate() {
            if only.is_some_and(|o| o != i) {
                continue;
            }
            let (src, from, notes) = if i == self.cur {
                (
                    self.src.as_str(),
                    self.from.as_deref(),
                    self.notes.as_slice(),
                )
            } else {
                (e.src.as_str(), e.from.as_deref(), e.notes.as_slice())
            };
            if notes.is_empty() && only.is_none() {
                continue;
            }
            let label = e
                .key
                .as_ref()
                .map_or(e.name.clone(), |p| p.display().to_string());
            files.push((i, label, src, from, notes));
        }
        if files.is_empty() {
            self.message = format!(
                "no annotations to send: select text and press {}",
                self.key_for(Act::Annotate)
            );
            return;
        }
        if files.iter().any(|f| f.3.is_none()) {
            self.message = format!(
                "this pane was not opened by an agent, so there is nowhere to send annotations; {} copies them",
                self.key_for(Act::CopyNotes)
            );
            return;
        }
        let mut targets: Vec<(&str, String, Vec<usize>, usize)> = Vec::new();
        for (i, label, src, from, notes) in &files {
            let text = file_text(label, src, notes);
            let to = from.expect("checked above");
            match targets.iter_mut().find(|t| t.0 == to) {
                Some(t) => {
                    t.1.push('\n');
                    t.1.push_str(&text);
                    t.2.push(*i);
                    t.3 += notes.len();
                }
                None => targets.push((to, text, vec![*i], notes.len())),
            }
        }
        let mut sent = 0;
        let mut done = Vec::new();
        let mut failed = None;
        for (to, text, idx, n) in &targets {
            let ok = std::process::Command::new("rex")
                .args(["block", "send", "-b", to, "--", text])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|s| s.success());
            if ok {
                sent += n;
                done.extend(idx.iter().copied());
                let _ = std::process::Command::new("rex")
                    .args(["block", "focus", to])
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status();
            } else {
                failed = Some(to.to_string());
            }
        }
        let relay = done.contains(&self.cur);
        for i in done {
            if i == self.cur {
                self.notes.clear();
            } else {
                self.files[i].notes.clear();
            }
            self.files[i].review = false;
            // Sent: the version commented on is read, so the agent's
            // answer shows as changes to it.
            self.mark_read(i);
        }
        if relay {
            self.relayout(&mut Vec::new());
        }
        self.apply_notes();
        self.message = match failed {
            Some(to) => format!("could not paste into {to}; the agent's pane may be closed"),
            None if sent == 0 => {
                "said you reviewed it, with no annotations; press Enter in the agent's pane".into()
            }
            None => format!(
                "pasted {sent} annotation{} into the agent's pane; review and press Enter there",
                if sent == 1 { "" } else { "s" }
            ),
        };
    }
}

/// Coming back after Rex restarts.
impl Pager {
    /// What `mog --resume` needs to bring this mog back: its files that
    /// can be read again, as they are now.
    fn resume_state(&self) -> crate::resume::State {
        use crate::resume::{File, Saved};
        let mut st = crate::resume::State {
            args: self.args.clone(),
            zoom: (self.view_level != self.view_start).then_some(self.view_level),
            ..Default::default()
        };
        for (i, e) in self.files.iter().enumerate() {
            let Some(path) = &e.key else { continue };
            if i == self.cur {
                st.cur = st.files.len();
            }
            let f = if i == self.cur {
                File {
                    path: path.clone(),
                    view: self.anchor(),
                    source: self.source,
                    notes: self.notes.iter().map(Saved::from).collect(),
                    from: self.from.clone(),
                    review: e.review,
                }
            } else {
                File {
                    path: path.clone(),
                    view: e.view,
                    source: e.source,
                    notes: e.notes.iter().map(Saved::from).collect(),
                    from: e.from.clone(),
                    review: e.review,
                }
            };
            st.files.push(f);
        }
        st.cur = st.cur.min(st.files.len().saturating_sub(1));
        st
    }

    /// Saves this mog's state to start again from it, as `mog --resume`,
    /// and sets it to quit for that. Why not, if it cannot.
    fn restart(&mut self) -> Option<String> {
        if self.edit.is_some() {
            self.finish_edit();
        }
        let st = self.resume_state();
        if st.files.is_empty() {
            let why = "it shows piped input, which cannot be read again";
            self.message = format!("not restarted: {why}");
            return Some(why.into());
        }
        let r = self
            .resume
            .get_or_insert_with(|| crate::resume::Resume::new(String::new(), None, None));
        r.save(&st);
        let id = r.id.clone();
        // The new mog may not read what this one saves, if its format
        // changed in a way it cannot convert, or if it is older: ask it
        // first, and keep running if not, losing nothing.
        if let Err(why) = can_take_over(&self.program, &id) {
            self.message = format!("not restarted: {why}; quit and open it again when you like");
            return Some(why);
        }
        self.restarting = Some(id);
        // Not quit by the user: Rex's record stays, for the new mog.
        self.signalled = true;
        None
    }

    /// Shows `msg` in the bottom line until the next key.
    pub fn say(&mut self, msg: String) {
        self.message = msg;
    }

    /// Saves the state for resuming, if it changed.
    fn persist(&mut self) {
        if self.resume.is_none() || self.doc.lines.is_empty() {
            return;
        }
        let st = self.resume_state();
        if let Some(r) = &mut self.resume {
            r.save(&st);
        }
    }

    /// Opens the files of a resumed mog around the one already shown,
    /// which is `st.files[st.cur]`, each as it was left.
    pub fn resume_from(&mut self, st: &crate::resume::State) {
        if let Some(z) = st.zoom {
            self.view_level = z;
        }
        let Some(cur) = st.files.get(st.cur) else {
            return;
        };
        self.restore = Some(cur.view);
        self.source = cur.source;
        self.notes = cur.notes.iter().map(Note::from).collect();
        self.from = cur.from.clone();
        let mut before = Vec::new();
        let mut after = Vec::new();
        for (k, f) in st.files.iter().enumerate() {
            if k == st.cur {
                continue;
            }
            let Ok((load, dir)) = loader(&f.path, false) else {
                continue;
            };
            let Ok(src) = load() else { continue };
            let name = f
                .path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let key = std::fs::canonicalize(&f.path).unwrap_or(f.path.clone());
            let mut e = Entry::new(name, Some(key), dir);
            e.old = crate::changes::baseline(e.key.as_deref(), &src);
            e.load = load;
            e.src = src;
            e.watch = Some((f.path.clone(), stamp(&f.path)));
            e.view = f.view;
            e.source = f.source;
            e.notes = f.notes.iter().map(Note::from).collect();
            e.from = f.from.clone();
            e.review = f.review;
            if k < st.cur {
                before.push(e);
            } else {
                after.push(e);
            }
        }
        self.cur = before.len();
        let mut first = std::mem::take(&mut self.files);
        for e in &mut first {
            e.review = cur.review;
        }
        self.files = before.into_iter().chain(first).chain(after).collect();
        self.prev = self.cur;
    }
}

/// Changes since a file was last read.
impl Pager {
    /// Whether file `i` changed since it was last read.
    fn unread(&self, i: usize) -> bool {
        let (old, src) = if i == self.cur {
            (&self.old, &self.src)
        } else {
            (&self.files[i].old, &self.files[i].src)
        };
        // Or a picture it shows changed.
        old != src
            || self.files[i]
                .key
                .as_deref()
                .is_some_and(|k| crate::changes::as_read(k, old) != *old)
    }

    /// Makes the version of file `i` on screen the one last read; the
    /// caller lays the shown file out again.
    fn mark_read(&mut self, i: usize) {
        let key = self.files[i].key.clone();
        let src = if i == self.cur {
            self.old = self.src.clone();
            self.changes.clear();
            &self.src
        } else {
            let e = &mut self.files[i];
            e.old = e.src.clone();
            e.laid = None;
            &e.src
        };
        if let Some(k) = key {
            crate::changes::save(&k, src);
        }
    }

    fn say_changes(&mut self) {
        let n = self.changes.len();
        if n > 0 && self.show_changes {
            self.message = format!(
                "{n} change{} since you last read this: {} goes to the next, {} marks it read",
                if n == 1 { "" } else { "s" },
                self.key_for(Act::NextChange),
                self.key_for(Act::MarkRead),
            );
        }
    }

    /// Scrolls to the next or previous change, a little below the top.
    fn goto_change(&mut self, next: bool) {
        let at = |p: usize| p.saturating_sub(2);
        let n = self.change_at.len();
        let k = match self.at_change {
            // Still where the last jump left it: count on from that change.
            Some((k, top)) if top == self.top && k < n => {
                if next {
                    (k + 1 < n).then_some(k + 1)
                } else {
                    k.checked_sub(1)
                }
            }
            _ if next => self.change_at.iter().position(|&p| at(p) >= self.top),
            _ => self.change_at.iter().rposition(|&p| at(p) < self.top),
        };
        match k {
            Some(k) => {
                self.top = at(self.change_at[k]);
                self.clamp();
                self.at_change = Some((k, self.top));
                let line = self.change_at[k];
                self.caret = (line, cursor::first_char(&self.doc, line));
                self.want = self.caret.1;
                self.message = format!("change {} of {n}", k + 1);
            }
            None if n == 0 => {
                self.message = if self.show_changes {
                    "no changes since you last read this".into()
                } else {
                    format!(
                        "changes are hidden; {} shows them",
                        self.key_for(Act::Changes)
                    )
                }
            }
            None => {
                self.message = format!("no more changes {}", if next { "below" } else { "above" })
            }
        }
    }
}

/// The text of `cells` between columns `from` and `to`, inclusive, as the
/// file has it now: without words shown as removed, or the space they
/// leave. Says whether any were left out.
fn current_text(cells: &[Cell], from: usize, to: usize) -> (String, bool) {
    let mut text = String::new();
    let mut gone = false;
    let mut col = 0;
    let mut skipped = false;
    for c in cells {
        if col >= from && col <= to && !c.st.tag {
            if c.st.removed {
                gone = true;
                skipped = true;
            } else if skipped && c.s == " " && (text.is_empty() || text.ends_with(' ')) {
                // The space after a removed word, next to one already kept.
            } else {
                text.push_str(&c.s);
                skipped = false;
            }
        }
        col += c.w;
    }
    (text, gone)
}

/// Inline code is coloured instead of shaded, which keeps runs of short
/// code spans, as in tables of keys, from turning into a row of boxes.
/// Code blocks keep their shading. A search match keeps its own colours.
fn inline_code(st: &Style) -> Cow<'_, Style> {
    let mut s = st.clone();
    s.code = false;
    if s.found == 0 && s.fg.is_none() {
        s.fg = Some(INLINE_CODE);
    }
    Cow::Owned(s)
}

/// `dir` with the home directory shown as `~`.
fn tilde(dir: &Path) -> String {
    if let Some(home) = std::env::var_os("HOME").filter(|h| !h.is_empty())
        && let Ok(rest) = dir.strip_prefix(&home)
    {
        return Path::new("~").join(rest).display().to_string();
    }
    dir.display().to_string()
}

/// A diagram or picture shown on its own, zoomed: at 1, its natural size,
/// where its text is as large as the terminal's; panned when larger than
/// the pane.
struct Viewer {
    zoom: Rc<crate::layout::Zoom>,
    /// What `y` copies: a diagram's source, or a picture's alt text.
    text: String,
    /// The cell size, and the picture's natural size for it, in device
    /// pixels.
    cell: (usize, usize),
    natural: (f64, f64),
    /// How large it is shown: 1 is natural size.
    level: f64,
    /// The image the terminal has, made for this zoom level or, until one
    /// is, for another, which it stretches.
    img: Option<Shown>,
    /// When the zoom last changed: a sharp image waits until it settles.
    changed: Option<Instant>,
    /// The pane cell of the picture's top left corner as shown: above or
    /// left of the pane when the picture is larger than it.
    at: (isize, isize),
    /// Where a drag that pans was last.
    drag: Option<(usize, usize)>,
    /// Whether the button is down and the mouse has not moved: letting go
    /// then is a click, which goes back to the page.
    click: bool,
}

/// An image of the viewer's picture, as the terminal has it.
struct Shown {
    img: Rc<Img>,
    key: String,
    /// The zoom level it was made for, and whether it is as sharp as it
    /// gets there: not while a sharper render is on its way.
    level: f64,
    sharp: bool,
    /// Its pixels per device pixel of the picture at natural size.
    per: f64,
    /// Its size in pixels, padded to whole cells.
    canvas: (u32, u32),
}

impl Viewer {
    /// The picture's size in cells.
    fn size(&self) -> (usize, usize) {
        let (cw, ch) = self.cell;
        (
            ((self.natural.0 * self.level / cw as f64).ceil() as usize).max(1),
            ((self.natural.1 * self.level / ch as f64).ceil() as usize).max(1),
        )
    }

    /// The zoom levels allowed in a pane of `room` cells: down to where
    /// the picture fits it, if that is below natural size, and up to
    /// `MAX_ZOOM`, or as far as `VIEWER_PIXELS` allows.
    fn range(&self, room: (usize, usize)) -> (f64, f64) {
        let (cw, ch) = self.cell;
        let (w, h) = self.natural;
        let fit = ((room.0 * cw) as f64 / w).min((room.1 * ch) as f64 / h);
        let hi = (VIEWER_PIXELS / (w * h)).sqrt().min(MAX_ZOOM);
        (fit.min(1.0).min(hi), hi)
    }
}

/// `zoom`'s natural size for cells of `cell` device pixels: as on the
/// page, a 22-pixel row of CSS text to a cell, with no cap on height.
fn natural_size(zoom: &crate::layout::Zoom, cell: (usize, usize)) -> (f64, f64) {
    let k = cell.1 as f64 / crate::raster::CSS_PER_ROW / zoom.scale as f64;
    (
        (zoom.px.width() as f64 * k).max(1.0),
        (zoom.px.height() as f64 * k).max(1.0),
    )
}

/// The most pixels a picture in the viewer may have, so that a giant
/// diagram, or a deep zoom, does not send hundreds of megabytes to the
/// terminal.
const VIEWER_PIXELS: f64 = 16_000_000.0;
/// The viewer's zoom: how far in, and by how much a step.
const MAX_ZOOM: f64 = 8.0;
const ZOOM_STEP: f64 = 1.25;
/// How long the zoom stays put before a sharp image is made for it.
const SETTLE: Duration = Duration::from_millis(300);

impl Pager {
    /// Shows `p` on its own, if it is a diagram or a picture, keeping the
    /// spot at `anchor`, a pane cell, in place: where a click was. Without
    /// one, the cursor if it is on the picture, or else the middle of what
    /// shows of it.
    fn open_viewer(&mut self, p: &Placed, anchor: Option<(usize, usize)>, b: &mut Vec<u8>) -> bool {
        let Some(zoom) = p.zoom.clone() else {
            return false;
        };
        let text = if p.text.is_empty() {
            (p.line..p.line + p.rows)
                .filter_map(|i| self.doc.lines.get(i))
                .map(|l| l.plain().trim().to_string())
                .filter(|t| !t.is_empty())
                .collect::<Vec<_>>()
                .join(" ")
        } else {
            p.text.clone()
        };
        let (vc, vr) = self.viewer_room();
        // Where the picture is in the pane now.
        let mut from = (p.col as isize, p.line as isize - self.top as isize);
        let row = self.caret.0 as isize - self.top as isize;
        let on = (p.line..p.line + p.rows).contains(&self.caret.0)
            && (p.col..p.col + p.cols).contains(&self.caret.1)
            && (0..vr as isize).contains(&row);
        let mid = |start: isize, n: usize, room: usize| {
            let (lo, hi) = (start.max(0), (start + n as isize).min(room as isize));
            (lo < hi).then(|| ((lo + hi) / 2) as usize)
        };
        let anchor = match anchor {
            Some(a) => a,
            None if on => (self.caret.1, row as usize),
            None => match (mid(from.0, p.cols, vc), mid(from.1, p.rows, vr)) {
                (Some(x), Some(y)) => (x, y),
                // Off the pane: from its middle.
                _ => {
                    let a = (vc / 2, vr / 2);
                    from = (
                        a.0 as isize - p.cols as isize / 2,
                        a.1 as isize - p.rows as isize / 2,
                    );
                    a
                }
            },
        };
        let cell = (self.gfx.cw.max(1), self.gfx.ch.max(1));
        let mut v = Viewer {
            natural: natural_size(&zoom, cell),
            zoom,
            text,
            cell,
            level: 1.0,
            img: None,
            changed: None,
            at: (0, 0),
            drag: None,
            click: false,
        };
        let (lo, hi) = v.range((vc, vr));
        v.level = self.view_level.clamp(lo, hi);
        self.viewer = Some(v);
        self.place_viewer(anchor, from, (p.cols, p.rows));
        self.hover = None;
        self.blank(b);
        true
    }

    /// The nearest picture to the cursor that the viewer can show.
    fn picture_near(&self) -> Option<Placed> {
        let at = self.caret.0;
        self.doc
            .images
            .iter()
            .filter(|p| p.zoom.is_some())
            .min_by_key(|p| {
                if at < p.line {
                    p.line - at
                } else {
                    at.saturating_sub(p.line + p.rows - 1)
                }
            })
            .cloned()
    }

    /// The picture the viewer can show at `pos`, a page position.
    fn picture_at(&self, pos: (usize, usize)) -> Option<Placed> {
        self.doc
            .images
            .iter()
            .find(|p| {
                p.zoom.is_some()
                    && (p.line..p.line + p.rows).contains(&pos.0)
                    && (p.col..p.col + p.cols).contains(&pos.1)
            })
            .cloned()
    }

    /// The pane's room for the viewer: all but the bottom line.
    fn viewer_room(&self) -> (usize, usize) {
        (self.cols.max(1), self.rows.saturating_sub(1).max(1))
    }

    /// Places the picture, as now sized, so that the spot at `anchor`, a
    /// pane cell, stays there: the spot it was when the picture was at
    /// `from` and `size`, in cells.
    fn place_viewer(&mut self, anchor: (usize, usize), from: (isize, isize), size: (usize, usize)) {
        let Some(v) = &mut self.viewer else {
            return;
        };
        let to = v.size();
        let keep = |a: usize, from: isize, n: usize, to: usize| {
            let f = ((a as f64 + 0.5 - from as f64) / n.max(1) as f64).clamp(0.0, 1.0);
            (a as f64 + 0.5 - f * to as f64).round() as isize
        };
        v.at = (
            keep(anchor.0, from.0, size.0, to.0),
            keep(anchor.1, from.1, size.1, to.1),
        );
        self.clamp_viewer();
    }

    /// Zooms to `level`, within what the picture allows, keeping the
    /// middle of what shows in place.
    fn zoom_viewer(&mut self, level: f64) {
        let room = self.viewer_room();
        let Some(v) = &mut self.viewer else {
            return;
        };
        let (lo, hi) = v.range(room);
        let level = level.clamp(lo, hi);
        if (level - v.level).abs() < 1e-9 {
            return;
        }
        let (from, size) = (v.at, v.size());
        let mid = |at: isize, n: usize, room: usize| {
            ((at.max(0) + (at + n as isize).min(room as isize)) / 2).max(0) as usize
        };
        let anchor = (mid(from.0, size.0, room.0), mid(from.1, size.1, room.1));
        v.level = level;
        v.changed = Some(Instant::now());
        self.view_level = level;
        self.place_viewer(anchor, from, size);
    }

    /// Goes back to the page.
    fn close_viewer(&mut self, b: &mut Vec<u8>) {
        self.viewer = None;
        self.viewer_due = None;
        self.drawn_top = None;
        self.blank(b);
    }

    /// Keeps the picture on the pane: all of it when it fits, and none of
    /// the pane empty along a side where it does not.
    fn clamp_viewer(&mut self) {
        let room = self.viewer_room();
        let Some(v) = &mut self.viewer else {
            return;
        };
        let (c, r) = v.size();
        let bound = |at: isize, n: usize, room: usize| {
            let end = room as isize - n as isize;
            at.clamp(end.min(0), end.max(0))
        };
        v.at = (bound(v.at.0, c, room.0), bound(v.at.1, r, room.1));
    }

    /// Moves the picture by cells, along a side where it is larger than
    /// the pane.
    fn pan_viewer(&mut self, dx: isize, dy: isize) {
        let room = self.viewer_room();
        let Some(v) = &mut self.viewer else {
            return;
        };
        let (c, r) = v.size();
        if c > room.0 {
            v.at.0 = v.at.0.saturating_add(dx);
        }
        if r > room.1 {
            v.at.1 = v.at.1.saturating_add(dy);
        }
        self.clamp_viewer();
    }

    /// Handles a key in the viewer.
    fn viewer_key(&mut self, k: KeyInput, b: &mut Vec<u8>) {
        let (vc, vr) = self.viewer_room();
        let (vc, vr) = (vc as isize, vr as isize);
        let ctrl = k.mods().contains(Mods::CTRL);
        let sx = (vc / 8).max(1);
        let level = self.viewer.as_ref().map_or(1.0, |v| v.level);
        // How far the picture moves: right and down.
        let (dx, dy) = match k.key() {
            Key::Esc | Key::Char('q') => return self.close_viewer(b),
            _ if self.keys.page.binds(Act::View, k) => return self.close_viewer(b),
            Key::Char('+') => return self.zoom_viewer(level * ZOOM_STEP),
            Key::Char('-') => return self.zoom_viewer(level / ZOOM_STEP),
            Key::Char('=') => return self.zoom_viewer(self.view_start),
            Key::Char('y') => {
                let text = self
                    .viewer
                    .as_ref()
                    .map(|v| v.text.clone())
                    .unwrap_or_default();
                if text.is_empty() {
                    self.message = "nothing to copy".into();
                } else {
                    Self::clip(b, &text);
                    self.message = "copied".into();
                }
                return;
            }
            Key::Char('h') | Key::Left => (sx, 0),
            Key::Char('l') | Key::Right => (-sx, 0),
            Key::Char('k') | Key::Up => (0, 2),
            Key::Char('j') | Key::Down => (0, -2),
            Key::Char('u') if ctrl => (0, vr / 2),
            Key::Char('d') if ctrl => (0, -vr / 2),
            Key::Char('b') if ctrl => (0, vr),
            Key::PageUp => (0, vr),
            Key::Char('f') if ctrl => (0, -vr),
            Key::Char(' ') | Key::PageDown => (0, -vr),
            Key::Char('g') | Key::Home => (isize::MAX, isize::MAX),
            Key::Char('G') | Key::End => (0, isize::MIN),
            Key::Char('0') | Key::Char('^') => (isize::MAX, 0),
            Key::Char('$') => (isize::MIN, 0),
            _ => return,
        };
        self.pan_viewer(dx, dy);
    }

    /// Handles the mouse in the viewer: the wheel and dragging pan, and a
    /// click goes back to the page.
    fn viewer_mouse(&mut self, m: Mouse, b: &mut Vec<u8>) {
        let Some(v) = &mut self.viewer else {
            return;
        };
        match m.button {
            64 => self.pan_viewer(0, 3),
            65 => self.pan_viewer(0, -3),
            66 => self.pan_viewer(6, 0),
            67 => self.pan_viewer(-6, 0),
            0 if !m.release => (v.drag, v.click) = (Some((m.col, m.row)), true),
            32 => {
                if let Some((c, r)) = v.drag
                    && (c, r) != (m.col, m.row)
                {
                    v.drag = Some((m.col, m.row));
                    v.click = false;
                    self.pan_viewer(m.col as isize - c as isize, m.row as isize - r as isize);
                }
            }
            _ if m.release => {
                let click = v.click && v.drag.is_some();
                (v.drag, v.click) = (None, false);
                if click {
                    self.close_viewer(b);
                }
            }
            _ => {}
        }
    }

    /// Makes the image for the zoom level once the zoom has settled; until
    /// then, the terminal stretches the one it has. A diagram zoomed past
    /// the pixels it was drawn with is drawn again, in the background, at
    /// a scale where it is sharp.
    fn sharpen(&mut self, b: &mut Vec<u8>) {
        let Some(v) = &self.viewer else {
            return;
        };
        if v.img
            .as_ref()
            .is_some_and(|s| s.level == v.level && s.sharp)
        {
            self.viewer_due = None;
            return;
        }
        if v.img.is_some()
            && let Some(t) = v.changed
            && Instant::now() < t + SETTLE
        {
            self.viewer_due = Some(t + SETTLE);
            return;
        }
        self.viewer_due = None;
        let zoom = Rc::clone(&v.zoom);
        let (level, natural, cell, (cols, rows)) = (v.level, v.natural, v.cell, v.size());
        // Device pixels per pixel of what it was drawn with.
        let k = natural.0 * level / zoom.px.width() as f64;
        let mut sharp = true;
        let px = match &zoom.again {
            Some(again) if k > 1.0 => {
                // Whole scales, so that a few renders serve every level.
                let scale = (zoom.scale as f64 * k).ceil() as f32;
                let key = format!("{}\n@{scale}", zoom.key);
                let again = Arc::clone(again);
                match self.gfx.jobs.get(&key, move || again(scale)) {
                    Some(Ok(px)) => px,
                    Some(Err(_)) => Arc::clone(&zoom.px),
                    // Drawn when it is ready; until then, stretched.
                    None if v.img.is_some() => return,
                    None => {
                        sharp = false;
                        Arc::clone(&zoom.px)
                    }
                }
            }
            _ => Arc::clone(&zoom.px),
        };
        // Never more pixels than it has: past that, the terminal stretches.
        let k = (natural.0 * level / px.width() as f64).min(1.0);
        let iw = ((px.width() as f64 * k).round() as u32).max(1);
        let ih = ((px.height() as f64 * k).round() as u32).max(1);
        let per = iw as f64 / (natural.0 * level);
        let canvas = (
            (((cols * cell.0) as f64 * per).ceil() as u32).max(iw),
            (((rows * cell.1) as f64 * per).ceil() as u32).max(ih),
        );
        let key = format!(
            "view {:p} {iw}x{ih} {}x{}",
            Rc::as_ptr(&zoom),
            canvas.0,
            canvas.1
        );
        let img = self
            .gfx
            .image(key.clone(), move || scaled(&px, iw, ih, canvas.0, canvas.1));
        let shown = Shown {
            img,
            key,
            level,
            sharp,
            per: per * level,
            canvas,
        };
        let old = self.viewer.as_mut().and_then(|v| v.img.replace(shown));
        // The terminal lets go of the one before.
        if let Some(old) = old
            && self
                .viewer
                .as_ref()
                .and_then(|v| v.img.as_ref())
                .is_some_and(|s| s.key != old.key)
        {
            let _ = write!(b, "\x1b_Ga=d,d=I,q=2,i={}\x1b\\", old.img.id);
            self.gfx.imgs.remove(&old.key);
            self.placed.remove(&old.img.id);
        }
    }

    fn draw_viewer(&mut self, b: &mut Vec<u8>) {
        // Made again if the cells changed size, as on a font change.
        let cell = (self.gfx.cw.max(1), self.gfx.ch.max(1));
        if let Some(v) = &mut self.viewer
            && v.cell != cell
        {
            v.cell = cell;
            v.natural = natural_size(&v.zoom, cell);
            v.changed = None;
            if let Some(s) = &mut v.img {
                s.sharp = false;
                s.level = -1.0;
            }
        }
        self.sharpen(b);
        self.clamp_viewer();
        let Some(v) = &self.viewer else {
            return;
        };
        let (vc, vr) = self.viewer_room();
        let (cw, ch) = cell;
        let (cols, rows) = v.size();
        // Upload before the synchronized frame, so it stays short.
        if let Some(s) = &v.img
            && !s.img.sent.get()
        {
            s.img.transmit(b);
        }
        // Line by line, not with ESC [2J: Rex drops pictures cleared with
        // the screen, the page's and this one. Placing it again replaces it.
        b.extend_from_slice(b"\x1b[?2026h\x1b[?25l\x1b[0m");
        for y in 0..self.rows {
            let _ = write!(b, "\x1b[{};1H\x1b[2K", y + 1);
        }
        let (ax, ay) = v.at;
        let (left, top) = (ax.max(0) as usize, ay.max(0) as usize);
        // The part on the pane, in whole cells.
        let (x, y) = ((-ax).max(0) as usize, (-ay).max(0) as usize);
        let c = cols.saturating_sub(x).min(vc - left).max(1);
        let r = rows.saturating_sub(y).min(vr - top).max(1);
        if let Some(s) = &v.img {
            // Its pixels per device pixel of the picture as shown.
            let f = s.per / v.level;
            let px = |n: usize, len: usize| (n * len) as f64 * f;
            let sx = (px(x, cw).round() as u32).min(s.canvas.0 - 1);
            let sy = (px(y, ch).round() as u32).min(s.canvas.1 - 1);
            let sw = (px(c, cw).round() as u32).clamp(1, s.canvas.0 - sx);
            let sh = (px(r, ch).round() as u32).clamp(1, s.canvas.1 - sy);
            let _ = write!(
                b,
                "\x1b[{};{}H\x1b_Ga=p,q=2,C=1,i={},p=1,x={sx},y={sy},w={sw},h={sh},c={c},r={r}\x1b\\",
                top + 1,
                left + 1,
                s.img.id,
            );
            self.placed.insert(s.img.id);
        }
        // The bottom line: what the keys do, or a message; the zoom, and
        // where the view is, across and down, as on the page.
        let dim = Style {
            dim: true,
            ..Style::default()
        };
        use crate::layout::key;
        let back = match self.keys.page.first(Act::View) {
            Some(k) => format!("{} or {} back", key("click"), key(&k)),
            None => format!("{} back", key("click")),
        };
        let zoom = format!("{} {} zoom", key("+"), key("-"));
        let fits = cols <= vc && rows <= vr;
        let mut cs = if !self.message.is_empty() {
            cells(&self.message, &dim)
        } else {
            let mut parts = vec![back, zoom];
            if !fits {
                parts.push(format!("{} or {} move", key("drag"), key("hjkl")));
            }
            parts.push(format!("{} copy", key("y")));
            crate::layout::hint_cells(&parts.join(" · "), &Style::default())
        };
        let mut parts = Vec::new();
        if (v.level - 1.0).abs() > 0.005 {
            parts.push((format!("{:.0}%", v.level * 100.0), Mark::Quiet));
        }
        if let Some(g) = gauge(x, vc, cols) {
            parts.push((format!("↔ {g}"), Mark::Gauge));
        }
        if let Some(g) = gauge(y, vr, rows) {
            parts.push((format!("↕ {g}"), Mark::Gauge));
        }
        let right = self.boxes(parts);
        let room = self.cols;
        while width(&cs) + width(&right) + 2 > room && !cs.is_empty() {
            cs.pop();
        }
        let pad = room.saturating_sub(width(&cs) + width(&right));
        cs.extend(cells(&" ".repeat(pad), &Style::default()));
        cs.extend(right);
        let _ = write!(b, "\x1b[{};1H\x1b[0m\x1b[K", self.rows);
        self.write_line(
            b,
            &Line {
                cells: cs,
                ..Line::default()
            },
            room,
        );
        b.extend_from_slice(b"\x1b[?2026l");
    }
}

/// Whether `program`, the mog a restart would run, can take over the state
/// saved as `id`: it says so with `--resume ID --check`. One too old to
/// know `--check` cannot be relied on to read it.
fn can_take_over(program: &str, id: &str) -> Result<(), String> {
    if program.is_empty() {
        return Ok(());
    }
    let out = std::process::Command::new(program)
        .args(["--resume", id, "--check"])
        .env_remove("OSC7577_TOKEN")
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("{program}: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&out.stderr);
    if err.contains("--check") {
        return Err("the mog installed is older than this one".into());
    }
    let why = err.lines().next().unwrap_or("").trim();
    let why = why.strip_prefix("mog: ").unwrap_or(why);
    let why = why.split_once(": ").map_or(why, |(_, w)| w);
    Err(format!("the mog installed cannot take over: {why}"))
}

/// Appends to the file named by MOG_LOG, for finding out what a terminal says.
fn debug(msg: &str) {
    if let Some(path) = std::env::var_os("MOG_LOG")
        && let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
    {
        let _ = writeln!(f, "{msg}");
    }
}

/// The line with cells from column `from` to `to`, inclusive, tinted as
/// commented text.
fn tint(ln: &Line, from: usize, to: usize, strong: bool) -> Line {
    let mut out = ln.clone();
    // The cells in range, in runs between table rules; each run is tinted
    // from its first to its last real character, leaving out the margins
    // and padding that only lay the page out.
    let mut col = 0;
    let mut runs: Vec<Vec<usize>> = vec![Vec::new()];
    for (k, c) in ln.cells.iter().enumerate() {
        if col >= from && col <= to {
            if c.st.line {
                runs.push(Vec::new());
            } else {
                runs.last_mut().expect("one run at least").push(k);
            }
        }
        col += c.w;
    }
    let real = |k: &&usize| !ln.cells[**k].s.trim().is_empty() && !ln.cells[**k].st.tag;
    for run in runs {
        if let (Some(&a), Some(&e)) = (run.iter().find(real), run.iter().rev().find(real)) {
            for c in &mut out.cells[a..=e] {
                c.st.hilite = true;
                c.st.editing |= strong;
            }
        }
    }
    out
}

/// The line with cells from column `from` to `to`, inclusive, selected.
fn select(ln: &Line, from: usize, to: usize) -> Line {
    let mut out = ln.clone();
    let mut col = 0;
    for c in &mut out.cells {
        if col >= from && col <= to {
            c.st.mark = true;
        }
        col += c.w;
    }
    out
}

/// Cell index ranges, inclusive, of case-insensitive matches of `query`.
/// Where a view of `body` lines from `top` is in `total`, as ten cells: ━
/// for what is on screen, ─ for what is above and below. None if it all
/// fits.
fn gauge(top: usize, body: usize, total: usize) -> Option<String> {
    const W: usize = 10;
    if total <= body {
        return None;
    }
    let from = (top * W / total).min(W - 1);
    let to = ((top + body) * W).div_ceil(total).clamp(from + 1, W);
    Some(
        (0..W)
            .map(|k| {
                if (from..to).contains(&k) {
                    '━'
                } else {
                    '─'
                }
            })
            .collect(),
    )
}

fn occurrences(ln: &Line, query: &str) -> Vec<(usize, usize)> {
    let q = query.to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    // Lowercased text, with the cell each byte came from.
    let mut text = String::new();
    let mut owner = Vec::new();
    for (k, c) in ln.cells.iter().enumerate().filter(|(_, c)| !c.st.tag) {
        let low = c.s.to_lowercase();
        owner.extend(std::iter::repeat_n(k, low.len()));
        text.push_str(&low);
    }
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(at) = text[from..].find(&q) {
        let start = from + at;
        let end = start + q.len();
        out.push((owner[start], owner[end - 1]));
        from = end;
    }
    out
}

/// The screen column where cell `k` starts.
fn column(ln: &Line, k: usize) -> usize {
    ln.cells[..k].iter().map(|c| c.w).sum()
}

/// The line with its search matches marked; the one starting at column
/// `current`, if any, is marked as the current match.
fn highlight(ln: &Line, query: &str, current: Option<usize>) -> Line {
    let mut out = ln.clone();
    for (start, end) in occurrences(ln, query) {
        let kind = if current == Some(column(ln, start)) {
            2
        } else {
            1
        };
        for c in &mut out.cells[start..=end] {
            c.st.found = kind;
        }
    }
    out
}

/// The file a program path leads to, and that file's stamp.
type ProgramStamp = Option<(PathBuf, (u64, SystemTime))>;

/// A program file being watched for a new mog.
struct Upgrade {
    path: PathBuf,
    /// What it is now: the file it leads to, and that file's stamp.
    seen: ProgramStamp,
    /// A new one, and since when it has stayed the same.
    settling: Option<(ProgramStamp, Instant)>,
    auto: bool,
    /// Settled and working, to restart as once nothing is being written.
    ready: bool,
    /// Restarted, or said so: once is enough.
    done: bool,
}

/// Whether a new program file may be run on its own: owned by the user or
/// root, and neither it nor its folder writable by others.
fn trusted(path: &std::path::Path) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    let me = rustix::process::getuid().as_raw();
    let dir = path.parent().unwrap_or(path);
    for p in [path, dir] {
        let m = std::fs::metadata(p).map_err(|e| format!("{}: {e}", p.display()))?;
        if m.uid() != me && m.uid() != 0 {
            return Err(format!("{} belongs to another user", p.display()));
        }
        if m.mode() & 0o022 != 0 {
            return Err(format!("others can change {}", p.display()));
        }
    }
    Ok(())
}

/// How long a new program file must stay the same before it is used.
const UPGRADE_SETTLE: Duration = Duration::from_secs(2);

/// The file `path` leads to, through links such as Homebrew's, and its
/// stamp: an upgrade changes one or the other.
fn program_stamp(path: &std::path::Path) -> ProgramStamp {
    let real = std::fs::canonicalize(path).ok()?;
    let st = stamp(&real)?;
    Some((real, st))
}

fn stamp(path: &std::path::Path) -> Option<(u64, SystemTime)> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.len(), m.modified().ok()?))
}

/// What is pasted for one file's notes: each with the source lines it is
/// about, in the order of the file, or that it was reviewed with none.
fn file_text(label: &str, src: &str, notes: &[Note]) -> String {
    let f = source_frag(src, 100_000);
    let starts = block_starts(src);
    let block_of = |l: usize| {
        let s = f.lines.get(l).map_or(0, |ln| ln.src);
        starts.iter().rposition(|&st| st <= s).unwrap_or(0)
    };
    let mut found: Vec<_> = notes
        .iter()
        .map(|n| {
            let spot = notes::locate(&f, n, &block_of);
            let lines = spot
                .quote
                .map(|(a, e)| (f.lines[a.0].src + 1, f.lines[e.0].src + 1));
            (spot.after, n, lines)
        })
        .collect();
    found.sort_by_key(|x| x.0);
    let list: Vec<_> = found.iter().map(|(_, n, l)| (*n, *l)).collect();
    if list.is_empty() {
        format!("Reviewed {label}: no annotations.\n")
    } else {
        notes::prompt(label, &list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A key, in the binding syntax.
    fn press(s: &str) -> KeyInput {
        s.parse().unwrap()
    }
    use crate::raster::solid;

    fn pager(lines: usize, images: Vec<Placed>) -> Pager {
        let mut p = Pager::new(
            "a.md".into(),
            None,
            Box::new(|| Ok(String::new())),
            String::new(),
            gfx(),
        );
        p.doc = Frag {
            lines: vec![Line::default(); lines],
            images,
            ..Frag::default()
        };
        (p.rows, p.cols, p.gfx.cw, p.gfx.ch) = (5, 30, 20, 45);
        p
    }

    fn gfx() -> Gfx {
        Gfx::new(
            Heads::new(None).unwrap(),
            Jobs::new(1, || {}),
            ".".into(),
            "term".into(),
            true,
        )
    }

    fn img(id: u32) -> Rc<Img> {
        Rc::new(Img {
            id,
            sent: Default::default(),
            render: Box::new(|| solid(40, 160, [0; 3])),
        })
    }

    #[test]
    fn reviews_and_counts_in_the_status() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str, review: bool| {
            let path = dir.path().join(name);
            std::fs::write(&path, format!("# {name}\n\nSome text here.\n")).unwrap();
            Open {
                path,
                name: name.into(),
                delete: false,
                close: false,
                from: None,
                review,
                list: false,
            }
        };
        let a = file("a.md", false);
        let (load, _) = loader(&a.path, false).unwrap();
        let src = load().unwrap();
        let mut p = Pager::new("a.md".into(), a.path.canonicalize().ok(), load, src, gfx());
        (p.rows, p.cols) = (10, 60);
        let mut b = Vec::new();
        p.relayout(&mut b);
        assert!(p.status().is_empty(), "one file, nothing to say");
        assert!(p.bottom_line(), "but the mode shows");
        p.files[0].review = true;
        let only: Vec<String> = p.status().into_iter().map(|s| s.0).collect();
        assert_eq!(only, ["needs review"], "one file: no count");
        p.files[0].review = false;
        p.open(file("b.md", true), &mut b);
        let segs = |p: &Pager| p.status().into_iter().map(|s| s.0).collect::<Vec<_>>();
        assert_eq!(segs(&p), ["2 files", "1 to review", "needs review"]);
        assert_eq!(p.status()[2].1, Mark::Act, "this file waits for the user");
        p.notes.push(Note {
            quote: "Some".into(),
            text: "why?".into(),
            block: 1,
            nth: 0,
        });
        p.switch(0, &mut b);
        assert_eq!(segs(&p), ["2 files", "1 to review", "0/1 annotations"]);
        // A long page: where the view is.
        p.src = "line\n\n".repeat(40);
        p.relayout(&mut b);
        assert_eq!(p.gauge().as_deref(), Some("━━────────"));
        p.scroll(1000);
        assert_eq!(p.gauge().as_deref(), Some("────────━━"));
        // Asked again for a file already open: it waits again.
        p.files[1].review = false;
        p.open(file("b.md", true), &mut b);
        assert!(p.files[1].review && p.cur == 1);
        // Done with no agent pane to tell: it stays.
        assert!(!p.key(press("Ctrl+s"), &mut b));
        assert!(p.files[1].review && p.message.contains("not opened by an agent"));
        // Saved for resuming.
        assert!(p.resume_state().files.iter().any(|f| f.review));
    }

    #[test]
    fn files_open_switch_and_close() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str| {
            let path = dir.path().join(name);
            let body: String = (0..40).map(|i| format!("{name} line {i}\n\n")).collect();
            std::fs::write(&path, body).unwrap();
            Open {
                path,
                name: name.into(),
                delete: false,
                close: false,
                from: None,
                review: false,
                list: false,
            }
        };
        let (a, bb, c) = (file("a.md"), file("b.md"), file("c.md"));
        let (load, _) = loader(&a.path, false).unwrap();
        let src = load().unwrap();
        let key = std::fs::canonicalize(&a.path).ok();
        let mut p = Pager::new("a.md".into(), key, load, src, gfx());
        (p.rows, p.cols) = (10, 40);
        let mut b = Vec::new();
        p.relayout(&mut b);
        p.scroll(20);
        let names = |p: &Pager| p.files.iter().map(|e| e.name.clone()).collect::<Vec<_>>();
        let first = |p: &Pager| p.doc.lines[p.top].plain();

        p.open(bb.clone(), &mut b);
        p.open(c.clone(), &mut b);
        assert_eq!(names(&p), ["a.md", "b.md", "c.md"]);
        assert_eq!(p.cur, 2);
        assert!(
            p.files[..2].iter().all(|e| e.laid.is_some()),
            "hidden files keep their pages"
        );
        assert!(first(&p).starts_with("c.md line 0"));

        // Opening a file again shows it, at the place it was left.
        p.open(a.clone(), &mut b);
        assert_eq!((p.cur, p.files.len()), (0, 3));
        assert!(first(&p).starts_with("a.md line 10"), "{}", first(&p));

        assert!(!p.key(press("]"), &mut b));
        assert_eq!(p.cur, 1);
        assert!(!p.key(press("["), &mut b));
        assert!(!p.key(press("["), &mut b));
        assert_eq!(p.cur, 2, "wraps around");

        // The list opens on the file shown before; Tab and Shift-Tab move
        // round it, and Tab Enter goes back and forth between two files.
        assert!(!p.key(press("Tab"), &mut b));
        assert_eq!(p.list, Some(0));
        assert!(!p.key(press("Tab"), &mut b));
        assert_eq!(p.list, Some(1));
        assert!(!p.key(press("Shift+Tab"), &mut b));
        assert!(!p.key(press("Shift+Tab"), &mut b));
        assert_eq!(p.list, Some(2), "wraps around");
        assert!(!p.key(press("Esc"), &mut b));
        assert_eq!((p.list, p.cur), (None, 2));
        assert!(!p.key(press("Tab"), &mut b));
        assert!(!p.key(press("Enter"), &mut b));
        assert_eq!(p.cur, 0);
        assert!(!p.key(press("Tab"), &mut b));
        assert!(!p.key(press("Enter"), &mut b));
        assert_eq!(p.cur, 2);

        // The file list closes the selected file and keeps its row.
        assert!(!p.key(press("Tab"), &mut b));
        assert_eq!(p.list, Some(0));
        assert!(!p.key(press("g"), &mut b));
        assert!(!p.key(press("g"), &mut b));
        assert!(!p.key(press("x"), &mut b));
        assert_eq!(names(&p), ["b.md", "c.md"]);
        assert_eq!((p.list, p.cur), (Some(0), 1));
        assert!(!p.key(press("Enter"), &mut b));
        assert_eq!((p.list, p.cur), (None, 0));
        assert!(first(&p).starts_with("b.md line 0"));

        // Closing the shown file shows the next one, or the one before it.
        assert!(!p.key(press("Ctrl+w"), &mut b));
        assert_eq!(names(&p), ["c.md"]);
        assert!(first(&p).starts_with("c.md"));
        assert!(
            p.key(press("Ctrl+w"), &mut b),
            "closing the last file quits"
        );
    }

    #[test]
    fn piped_files_are_read_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mog-1.md");
        std::fs::write(&path, "# piped").unwrap();
        let (load, _) = loader(&path, true).unwrap();
        assert!(!path.exists());
        assert_eq!(load().unwrap(), "# piped");
        assert_eq!(load().unwrap(), "# piped");
    }

    #[test]
    fn inline_code_is_coloured_not_shaded() {
        let mut p = pager(1, vec![]);
        (p.gfx.bg, p.gfx.bg_ok) = ([0; 3], true);
        let code = Style {
            code: true,
            ..Style::default()
        };
        let mut ln = Line {
            cells: cells("ls", &code),
            ..Line::default()
        };
        let mut b = Vec::new();
        p.write_line(&mut b, &ln, 10);
        let inline = String::from_utf8_lossy(&b).into_owned();
        assert!(
            inline.contains(";33m") && !inline.contains(";48;2"),
            "{inline:?}"
        );
        ln.fill = true;
        b.clear();
        p.write_line(&mut b, &ln, 10);
        let block = String::from_utf8_lossy(&b).into_owned();
        assert!(
            block.contains(";48;2") && !block.contains(";33m"),
            "{block:?}"
        );
    }

    #[test]
    fn draw_crops_images() {
        let mut p = pager(
            20,
            vec![Placed {
                line: 1,
                col: 0,
                rows: 10,
                cols: 2,
                img: img(7),
                text: String::new(),
                zoom: None,
            }],
        );
        // A row goes to the bottom line, which shows where the view is.
        p.top = 3;
        let mut b = Vec::new();
        p.draw(&mut b);
        let s = String::from_utf8_lossy(&b);
        assert!(
            s.contains("\x1b[1;1H\x1b_Ga=p,q=2,C=1,i=7,p=1,x=0,y=90,w=40,h=180,c=2,r=4"),
            "{s:?}"
        );
        p.top = 12;
        b.clear();
        p.draw(&mut b);
        let s = String::from_utf8_lossy(&b);
        assert!(s.contains("\x1b[5S"), "scrolling scrolls the screen: {s:?}");
        assert!(!s.contains("a=p,q=2,C=1,i=7"), "offscreen image placed");
        b.clear();
        p.draw(&mut b);
        assert!(
            !String::from_utf8_lossy(&b).contains("\x1b[5S"),
            "no scroll without moving"
        );
    }

    /// Terminal output without its escape sequences.
    fn unstyled(s: &str) -> String {
        let mut out = String::new();
        let mut it = s.chars().peekable();
        while let Some(c) = it.next() {
            if c == '\x1b' && it.peek() == Some(&'[') {
                it.next();
                for c in it.by_ref() {
                    if c.is_ascii_alphabetic() {
                        break;
                    }
                }
            } else {
                out.push(c);
            }
        }
        out
    }

    #[test]
    fn writing_shows_how_to_finish() {
        let mut p = pager(0, vec![]);
        p.src = "Ship the parser first.\n".into();
        (p.rows, p.cols) = (10, 60);
        let mut b = Vec::new();
        p.relayout(&mut b);
        p.message.clear();
        p.hint = false;
        let bottom = |p: &Pager| {
            let mut out = Vec::new();
            p.draw_bottom(&mut out);
            unstyled(&String::from_utf8_lossy(&out))
        };
        assert!(!bottom(&p).contains("keep"));
        p.go((0, 9));
        p.key(press("a"), &mut b);
        p.message.clear();
        assert!(
            bottom(&p).contains("Enter keep · shift-Enter new line"),
            "{}",
            bottom(&p)
        );
        p.key(press("x"), &mut b);
        assert!(
            bottom(&p).contains("Enter keep"),
            "still, with text written"
        );
        p.key(press("Enter"), &mut b);
        p.message.clear();
        assert!(!bottom(&p).contains("keep"), "gone with insert mode");
    }

    /// A picture the viewer can show, rendered 3000 x 1500 at 3x.
    fn zoomable(line: usize, rows: usize, id: u32) -> Placed {
        Placed {
            line,
            col: 0,
            rows,
            cols: 10,
            img: img(id),
            text: "graph LR\n  A --> B".into(),
            zoom: Some(Rc::new(crate::layout::Zoom {
                px: Arc::new(image::RgbaImage::new(3000, 1500)),
                scale: 3.0,
                key: format!("z{id}"),
                again: None,
            })),
        }
    }

    #[test]
    fn viewer_pans_and_closes() {
        let mut p = pager(20, vec![zoomable(2, 3, 7)]);
        // The cursor on the diagram, halfway down and across it.
        p.caret = (3, 5);
        let mut b = Vec::new();
        p.handle_key(press("Alt+z"), &mut b);
        let v = p.viewer.as_ref().expect("alt-z opens the nearest picture");
        // A 45-pixel cell holds a 22-pixel row of text: 3000 / 3 * 45 / 22.
        assert_eq!(v.size(), (103, 23));
        assert_eq!(v.text, "graph LR\n  A --> B");
        // The spot under the cursor stays there: 0.55 of the way across,
        // 0.5 down.
        assert_eq!(v.at, (-51, -8));
        b.clear();
        p.draw(&mut b);
        let s = String::from_utf8_lossy(&b).into_owned();
        assert!(
            s.contains("\x1b[1;1H\x1b_Ga=p,q=2,C=1,i=")
                && s.contains(",x=1020,y=360,w=600,h=180,c=30,r=4"),
            "{s:?}"
        );
        assert!(!s.contains("\x1b[2J"), "Rex drops pictures with the screen");
        for k in ["l", "j"] {
            p.handle_key(press(k), &mut b);
        }
        assert_eq!(p.viewer.as_ref().unwrap().at, (-54, -10));
        for k in ["$", "G"] {
            p.handle_key(press(k), &mut b);
        }
        assert_eq!(
            p.viewer.as_ref().unwrap().at,
            (-73, -19),
            "panning stops at the edges"
        );
        p.handle_key(press("g"), &mut b);
        assert_eq!(p.viewer.as_ref().unwrap().at, (0, 0));
        p.cols = 100;
        b.clear();
        p.draw(&mut b);
        let s = String::from_utf8_lossy(&b).into_owned();
        let s = unstyled(&s);
        assert!(
            s.contains("click or alt-z back · + - zoom · drag or hjkl move · y copy")
                || s.contains("click or opt-z back · + - zoom · drag or hjkl move · y copy"),
            "{s:?}"
        );
        p.handle_key(press("z"), &mut b);
        assert!(p.viewer.is_some(), "other keys do nothing");
        p.handle_key(press("Alt+z"), &mut b);
        assert!(p.viewer.is_none(), "alt-z again goes back to the page");
        p.handle_key(press("Alt+z"), &mut b);
        p.handle_key(press("Esc"), &mut b);
        assert!(p.viewer.is_none(), "and so does Esc");
    }

    /// Draws the viewer as if its zoom had settled long ago.
    fn settled(p: &mut Pager, b: &mut Vec<u8>) -> String {
        if let Some(v) = &mut p.viewer {
            v.changed = None;
        }
        b.clear();
        p.draw(b);
        String::from_utf8_lossy(b).into_owned()
    }

    #[test]
    fn viewer_zooms() {
        let mut p = pager(20, vec![zoomable(2, 3, 7)]);
        p.caret = (3, 5);
        let mut b = Vec::new();
        p.handle_key(press("Alt+z"), &mut b);
        settled(&mut p, &mut b);
        let first = p.viewer.as_ref().unwrap().img.as_ref().unwrap().img.id;
        // Around the middle of what shows: cell (15, 2).
        p.handle_key(KeyInput::new(Key::Char('+'), Mods::NONE), &mut b);
        let v = p.viewer.as_ref().unwrap();
        assert_eq!((v.level, v.size(), v.at), (1.25, (128, 29), (-67, -11)));
        assert_eq!(p.view_level, 1.25, "the next picture opens at it");
        // Until it settles, the terminal stretches the image it has.
        b.clear();
        p.draw(&mut b);
        let s = String::from_utf8_lossy(&b).into_owned();
        assert!(p.viewer_due.is_some());
        assert!(
            s.contains(&format!("i={first},p=1,x=1072,y=396,w=480,h=144,c=30,r=4")),
            "{s:?}"
        );
        let s = settled(&mut p, &mut b);
        let v = p.viewer.as_ref().unwrap();
        let now = v.img.as_ref().unwrap();
        assert!(now.level == 1.25 && now.sharp && now.img.id != first);
        assert!(
            s.contains(&format!("\x1b_Ga=d,d=I,q=2,i={first}\x1b\\")),
            "the old one goes"
        );
        assert!(s.contains("x=1340,y=495,w=600,h=180,c=30,r=4"), "{s:?}");
        assert!(p.viewer_due.is_none());
        // As far as the pixels allow, and down to where it fits the pane.
        for _ in 0..20 {
            p.handle_key(KeyInput::new(Key::Char('+'), Mods::NONE), &mut b);
        }
        let hi = p.viewer.as_ref().unwrap().level;
        assert!((hi - (16e6 / (3000.0 * 1500.0 * (15.0 / 22.0f64).powi(2))).sqrt()).abs() < 1e-9);
        for _ in 0..20 {
            p.handle_key(press("-"), &mut b);
        }
        let v = p.viewer.as_ref().unwrap();
        assert!(
            (v.level - 180.0 / (1500.0 * 15.0 / 22.0)).abs() < 1e-9,
            "{}",
            v.level
        );
        assert!(v.size().0 <= 30 && v.size().1 <= 4);
        p.handle_key(press("="), &mut b);
        assert_eq!(p.viewer.as_ref().unwrap().level, 1.0, "= goes back");
        // The wheel with Ctrl or Alt does not zoom: neither reaches mog
        // reliably, through macOS, Rex and a remote connection.
        let m = |button| Mouse {
            button,
            col: 2,
            row: 1,
            release: false,
        };
        p.mouse(m(80), &mut b);
        p.mouse(m(72), &mut b);
        assert_eq!(p.viewer.as_ref().unwrap().level, 1.0);
    }

    #[test]
    fn viewer_draws_diagrams_again_to_zoom_in_sharp() {
        let mut z = zoomable(2, 3, 7);
        let again: crate::layout::Again = Arc::new(|scale| {
            let k = scale as f64 / 3.0;
            Ok(image::RgbaImage::new(
                (3000.0 * k) as u32,
                (1500.0 * k) as u32,
            ))
        });
        if let Some(zoom) = &mut z.zoom {
            Rc::get_mut(zoom).unwrap().again = Some(again);
        }
        let mut p = pager(20, vec![z]);
        let mut b = Vec::new();
        p.handle_key(press("Alt+z"), &mut b);
        settled(&mut p, &mut b);
        for _ in 0..3 {
            p.handle_key(KeyInput::new(Key::Char('+'), Mods::NONE), &mut b);
        }
        // 1.95 times: drawn again at 5x, as 3x has too few pixels.
        let want = p.viewer.as_ref().unwrap().size().0 * 20;
        let start = Instant::now();
        loop {
            settled(&mut p, &mut b);
            let s = p.viewer.as_ref().unwrap().img.as_ref().unwrap();
            if s.level != 1.0 && s.sharp {
                assert!(s.canvas.0 >= want as u32 - 1, "{} {want}", s.canvas.0);
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(5), "never drawn");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn viewer_finds_pictures() {
        let mut p = pager(40, vec![zoomable(2, 3, 7), zoomable(20, 3, 8)]);
        let mut plain = zoomable(30, 3, 9);
        plain.zoom = None;
        p.doc.images.push(plain);
        let near = |p: &Pager| p.picture_near().map(|p| p.line);
        assert_eq!(near(&p), Some(2));
        p.caret = (15, 0);
        assert_eq!(near(&p), Some(20));
        p.caret = (35, 0);
        assert_eq!(near(&p), Some(20), "a heading picture has no zoom");
        assert_eq!(p.picture_at((21, 4)).map(|p| p.line), Some(20));
        assert!(p.picture_at((21, 10)).is_none(), "beside it");
        assert!(p.picture_at((31, 0)).is_none());
        p.doc.images.clear();
        let mut b = Vec::new();
        p.handle_key(press("Alt+z"), &mut b);
        assert!(p.viewer.is_none());
        assert_eq!(p.message, "no diagram or picture to show");
    }

    #[test]
    fn a_click_on_a_picture_shows_it() {
        let mut p = pager(20, vec![zoomable(2, 3, 7)]);
        let m = |button, col, row, release| Mouse {
            button,
            col,
            row,
            release,
        };
        let mut b = Vec::new();
        p.mouse(m(0, 2, 0, false), &mut b);
        p.mouse(m(0, 2, 0, true), &mut b);
        assert!(p.viewer.is_none(), "a click on text moves the cursor");
        p.mouse(m(0, 2, 3, false), &mut b);
        p.mouse(m(0, 2, 3, true), &mut b);
        // The spot clicked stays under the mouse: a quarter of the way
        // across, half way down.
        assert_eq!(p.viewer.as_ref().map(|v| v.at), Some((-23, -8)));
        // The wheel pans; a drag moves the picture with the mouse.
        p.mouse(m(65, 2, 1, false), &mut b);
        assert_eq!(p.viewer.as_ref().unwrap().at, (-23, -11));
        p.mouse(m(0, 10, 2, false), &mut b);
        p.mouse(m(32, 4, 1, false), &mut b);
        p.mouse(m(0, 4, 1, true), &mut b);
        let v = p.viewer.as_ref().unwrap();
        assert_eq!((v.at, v.drag), ((-29, -12), None), "a drag is not a click");
        // A click goes back to the page.
        p.mouse(m(0, 5, 2, false), &mut b);
        p.mouse(m(0, 5, 2, true), &mut b);
        assert!(p.viewer.is_none(), "a click goes back");
    }

    #[test]
    fn mouse_selection_copies() {
        let line = |t: &str| Line {
            cells: cells(t, &Style::default()),
            ..Line::default()
        };
        let mut p = pager(0, vec![]);
        p.doc.lines = vec![line("first line"), line(""), line(""), line("last line")];
        p.doc.images.push(Placed {
            line: 1,
            col: 0,
            rows: 2,
            cols: 4,
            img: img(9),
            text: "graph LR\n  A --> B".into(),
            zoom: None,
        });
        let m = |button, col, row, release| Mouse {
            button,
            col,
            row,
            release,
        };
        let mut b = Vec::new();
        p.mouse(m(0, 6, 0, false), &mut b);
        p.mouse(m(32, 3, 3, false), &mut b);
        p.mouse(m(0, 3, 3, true), &mut b);
        let s = String::from_utf8_lossy(&b).into_owned();
        let want =
            base64::engine::general_purpose::STANDARD.encode("line\ngraph LR\n  A --> B\nlast");
        assert!(s.contains(&format!("\x1b]52;c;{want}\x1b\\")), "{s:?}");
        assert_eq!(p.message, "copied 4 lines");
        assert_eq!(p.selected_cols(0), Some((6, usize::MAX)));
        b.clear();
        p.mouse(m(0, 1, 0, false), &mut b);
        p.mouse(m(0, 1, 0, true), &mut b);
        assert!(p.sel.is_none() && b.is_empty(), "a click copies nothing");
    }

    #[test]
    fn table_selection_follows_cells() {
        let mut p = pager(0, vec![]);
        p.src =
            "Intro text.\n\n| Name | Qty |\n|---|---|\n| apple pie | 3 |\n| pear | 10 |\n".into();
        (p.rows, p.cols) = (20, 40);
        p.gfx.centre = false;
        let mut b = Vec::new();
        p.relayout(&mut b);
        let t = p.doc.tables[0].clone();
        assert_eq!(t.cols, [(1, 13), (14, 20)]);
        assert_eq!(t.text[1], ["apple pie", "3"]);
        // Rows of text: the header, then apple, then pear.
        let top = p.top;
        let row = |r: usize| t.line + t.rows[r].0 - top;
        let m = |button, col, row, release| Mouse {
            button,
            col,
            row,
            release,
        };
        let copied = |p: &mut Pager, events: &[Mouse]| {
            p.clicks = None;
            let mut b = Vec::new();
            for &e in events {
                p.mouse(e, &mut b);
            }
            let s = String::from_utf8_lossy(&b).into_owned();
            let data = s
                .rsplit("\x1b]52;c;")
                .next()
                .unwrap()
                .split('\x1b')
                .next()
                .unwrap();
            let text = base64::engine::general_purpose::STANDARD
                .decode(data)
                .unwrap();
            (String::from_utf8(text).unwrap(), p.message.clone())
        };
        let drag = |a: (usize, usize), h: (usize, usize)| {
            [
                m(0, a.0, a.1, false),
                m(32, h.0, h.1, false),
                m(0, h.0, h.1, true),
            ]
        };
        let click = |x, y| [m(0, x, y, false), m(0, x, y, true)];

        // Inside one cell: characters, and only that cell's.
        let got = copied(&mut p, &drag((2, row(1)), (6, row(1))));
        assert_eq!(got, ("apple".into(), "copied 1 cell".into()));
        assert_eq!(p.selected_cols(row(1) + top), Some((2, 6)));
        let got = copied(&mut p, &drag((2, row(1)), (12, row(1))));
        assert_eq!(got.0, "apple pie", "stops at the cell's edge");

        // Across cells: whole cells, as tab-separated values.
        let got = copied(&mut p, &drag((2, row(1)), (15, row(2))));
        assert_eq!(
            got,
            ("apple pie\t3\npear\t10".into(), "copied 4 cells".into())
        );
        assert_eq!(p.selected_cols(row(2) + top), Some((1, 19)));

        // Twice on a cell picks it; on a header, its column; three times, a row.
        let got = copied(&mut p, &[click(15, row(1)), click(15, row(1))].concat());
        assert_eq!(got, ("3".into(), "copied 1 cell".into()));
        let got = copied(&mut p, &[click(15, row(0)), click(15, row(0))].concat());
        assert_eq!(got.0, "Qty\n3\n10");
        let got = copied(
            &mut p,
            &[click(2, row(2)), click(2, row(2)), click(2, row(2))].concat(),
        );
        assert_eq!(got.0, "pear\t10");

        // From outside the table, rows come whole and rules are left out.
        let got = copied(&mut p, &drag((0, t.line - 2 - top), (3, row(2))));
        assert_eq!(got.0, "Intro text.\n\nName\tQty\napple pie\t3\npear\t10");
    }

    #[test]
    fn resting_on_a_picture_in_text() {
        use crate::layout::{Cell, cells};
        let mut p = pager(0, vec![]);
        (p.rows, p.cols) = (10, 40);
        let mut ln = cells("see ", &Style::default());
        ln.push(Cell {
            s: "cat".into(),
            w: 3,
            st: Style {
                pic: 9,
                hidden: true,
                ..Style::default()
            },
        });
        ln.extend(cells(" here", &Style::default()));
        p.doc.lines = vec![
            Line::default(),
            Line {
                cells: ln,
                ..Line::default()
            },
        ];
        let at = |row, col| Mouse {
            button: 35,
            row,
            col,
            release: false,
        };
        assert_eq!(p.inline_on_screen(), [(1, 4, 9, 3)]);
        assert_eq!(p.picture_under(at(1, 5)), Some((1, 4, 9)));
        assert_eq!(p.picture_under(at(1, 7)), None, "past it");
        assert_eq!(p.picture_under(at(0, 5)), None, "another line");
        p.help = true;
        assert_eq!(p.picture_under(at(1, 5)), None, "not over the help");
    }

    #[test]
    fn overlays_take_pictures_inside_text_away() {
        let mut p = pager(0, vec![]);
        p.inline_placed.insert(9, 2);
        p.hover = Some((1, 4, 9));
        let mut b = Vec::new();
        p.blank(&mut b);
        let out = String::from_utf8_lossy(&b);
        assert!(out.contains("i=9,p=2") && out.contains("i=9,p=3"), "{out}");
        assert!(p.inline_placed.is_empty() && p.hover.is_none());
    }

    #[test]
    fn only_a_program_others_cannot_change_restarts_on_its_own() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("mog-test-trust-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o755)).unwrap();
        let f = d.join("mog");
        std::fs::write(&f, "").unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(trusted(&f), Ok(()));
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o775)).unwrap();
        assert!(trusted(&f).unwrap_err().contains("others can change"));
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert!(trusted(&f).is_err(), "a folder anyone can write to");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_help_says_which_mog_it_is() {
        let p = pager(0, vec![]);
        let text = |l: &Vec<Cell>| l.iter().map(|c| c.s.as_str()).collect::<String>();
        let lines = p.help_lines();
        assert_eq!(
            text(&lines[0]),
            format!("mog {}", env!("CARGO_PKG_VERSION"))
        );
        assert!(text(&lines[1]).starts_with("mog (n.): a cat"));
        assert!(lines[1][0].st.italic && !lines[1][4].st.italic, "only mog");
    }

    #[test]
    fn mogs_own_lines_are_not_selected_text() {
        use crate::layout::cells;
        let mut p = pager(0, vec![]);
        let line = |s: &str, flip: bool| Line {
            cells: cells(s, &Style::default()),
            flip,
            ..Line::default()
        };
        p.doc.lines = vec![
            line("changed since you last read it", true),
            line("graph LR", false),
        ];
        p.sel = Some(((0, 0), (0, 10)));
        assert_eq!(p.selected_text(), "", "nothing to annotate");
        p.sel = Some(((0, 0), (1, 7)));
        assert_eq!(p.selected_text(), "graph LR");
    }

    #[test]
    fn long_tables_keep_their_header_in_view() {
        let mut p = pager(0, vec![]);
        (p.rows, p.cols) = (8, 40);
        let rows: String = (1..=30).map(|i| format!("| r{i} | {i} |\n")).collect();
        p.src = format!("Intro\n\n| Name | N |\n|---|---|\n{rows}\nAfter.\n");
        let mut b = Vec::new();
        p.relayout(&mut b);
        let t = p.doc.tables[0].clone();
        let head = t.line + t.rows[0].0;
        let text = |p: &Pager, y: usize| p.doc.lines[p.line_at(y)].plain();
        // At the table: its header is in view anyway.
        p.top = t.line;
        assert_eq!(p.pinned(), None);
        // Rows further down: the header and its rule over them.
        p.top = t.line + 10;
        assert_eq!(p.pinned(), Some((head, 2)));
        assert!(text(&p, 0).contains("Name") && text(&p, 1).contains('━'));
        assert_eq!(p.line_at(2), p.top + 2, "rows go on under it");
        // A click on the pinned header is on the header.
        let m = Mouse {
            button: 0,
            row: 0,
            col: 2,
            release: false,
        };
        assert_eq!(p.position(m).0, head);
        // Past the table, or near its end: not pinned.
        p.top = t.line + t.lines - 2;
        assert_eq!(p.pinned(), None);
    }

    #[test]
    fn marks_show_in_code_blocks() {
        let p = pager(0, vec![]);
        let code = |f: &dyn Fn(&mut Style)| {
            let mut st = Style {
                code: true,
                ..Style::default()
            };
            f(&mut st);
            let mut b = Vec::new();
            p.sgr(&mut b, &Style::default(), &st);
            String::from_utf8(b).unwrap()
        };
        // Annotated, with the bands hidden: the tint is still there.
        assert!(code(&|s| s.hilite = true).ends_with(";30;103m"));
        assert!(code(&|s| s.found = 2).ends_with(";1;97;41m"));
    }

    #[test]
    fn tint_leaves_out_margins_padding_and_rules() {
        use crate::layout::{Style, cells};
        let rule = Style {
            line: true,
            ..Style::default()
        };
        let mut c = cells("    Your clean laundry   ", &Style::default());
        c.extend(cells("│", &rule));
        c.extend(cells("  perfect ", &Style::default()));
        let ln = Line {
            cells: c,
            ..Line::default()
        };
        let lit: String = tint(&ln, 0, 99, false)
            .cells
            .iter()
            .map(|c| if c.st.hilite { '#' } else { '.' })
            .collect();
        assert_eq!(lit, "....##################......#######.");
    }

    #[test]
    fn bands_under_one_line_follow_their_numbers() {
        let mut p = pager(0, vec![]);
        p.src = "Ship the parser first, then the cache.\n".into();
        (p.rows, p.cols) = (30, 60);
        let note = |quote: &str, text: &str| crate::notes::Note {
            quote: quote.into(),
            text: text.into(),
            block: 0,
            nth: 0,
        };
        // Made last, but starting first: numbered first, banded first.
        p.notes = vec![note("cache", "later"), note("Ship the parser", "earlier")];
        let mut b = Vec::new();
        p.relayout(&mut b);
        let text: Vec<String> = p.doc.lines.iter().map(|l| l.plain()).collect();
        assert!(
            text[0].starts_with("¹Ship") && text[0].contains("²cache"),
            "{text:?}"
        );
        assert_eq!(&text[1..3], [" ¹ earlier", " ² later"].map(String::from));
        let tag = p.doc.lines[0].cells.iter().find(|c| c.st.tag).unwrap();
        assert!(
            tag.st.hilite && !tag.st.band,
            "highlight colours, not a band's"
        );
    }

    #[test]
    fn visual_mode_selects_copies_and_annotates() {
        let mut p = pager(0, vec![]);
        p.src =
            "First paragraph here.\n\nShip the parser first, then the cache.\n\nLast one.\n".into();
        (p.rows, p.cols) = (30, 50);
        let mut b = Vec::new();
        p.relayout(&mut b);
        let ship = (0..p.doc.lines.len())
            .find(|&i| p.doc.lines[i].plain().contains("Ship"))
            .unwrap();
        let keys = |p: &mut Pager, b: &mut Vec<u8>, ks: &[&str]| {
            for k in ks {
                p.key(press(k), b);
            }
        };
        p.go((ship, 0));
        // v e: the first word, by characters; y copies it and leaves.
        keys(&mut p, &mut b, &["v", "e"]);
        assert_eq!((p.mode(), p.selected_text().as_str()), (3, "Ship"));
        b.clear();
        keys(&mut p, &mut b, &["y"]);
        assert!(String::from_utf8_lossy(&b).contains("\x1b]52;c;U2hpcA=="));
        assert!(p.mode() == 1 && p.sel.is_none());
        // v alone is one character; V is the whole line; Esc leaves.
        keys(&mut p, &mut b, &["v"]);
        assert_eq!(p.selected_text(), "S");
        keys(&mut p, &mut b, &["V"]);
        assert_eq!(
            p.selected_text().trim(),
            "Ship the parser first, then the cache."
        );
        keys(&mut p, &mut b, &["Esc"]);
        assert!(p.mode() == 1 && p.sel.is_none());
        // y with nothing selected copies what a motion goes over.
        keys(&mut p, &mut b, &["y", "e"]);
        assert_eq!(p.register, ("Ship".into(), false));
        keys(&mut p, &mut b, &["y", "w"]);
        assert_eq!(p.register.0, "Ship", "to the next word, less the blank");
        keys(&mut p, &mut b, &["w", "y", "i", "w"]);
        assert_eq!(p.register.0, "the");
        assert_eq!(p.caret, (ship, 5), "on what it copied");
        keys(&mut p, &mut b, &["y", "y"]);
        assert_eq!(
            (p.register.0.trim(), p.register.1),
            ("Ship the parser first, then the cache.", true)
        );
        keys(&mut p, &mut b, &["y", "Esc"]);
        assert!(p.op.is_none() && p.pending.is_empty());
        p.go((ship, 0));
        // gn selects the next match of the search.
        p.query = "cache".into();
        keys(&mut p, &mut b, &["g", "n"]);
        assert_eq!((p.mode(), p.selected_text().as_str()), (3, "cache"));
        keys(&mut p, &mut b, &["Esc"]);
        // a with nothing selected annotates the word under the cursor.
        p.go((ship, 0));
        keys(&mut p, &mut b, &["w", "w", "a"]);
        assert_eq!(p.notes[0].quote, "parser");
        assert_eq!(p.mode(), 2);
    }

    #[test]
    fn bands_are_edited_with_vims_commands() {
        let mut p = pager(0, vec![]);
        p.src = "Ship the parser first.\n\nLast one.\n".into();
        (p.rows, p.cols) = (30, 50);
        let mut b = Vec::new();
        p.relayout(&mut b);
        let keys = |p: &mut Pager, b: &mut Vec<u8>, ks: &[&str]| {
            for k in ks {
                p.key(press(k), b);
            }
        };
        let typed = |p: &mut Pager, b: &mut Vec<u8>, s: &str| {
            for c in s.chars() {
                let k = match c {
                    '\n' => "Shift+Enter".to_string(),
                    ' ' => "Space".to_string(),
                    c => c.to_string(),
                };
                p.key(press(&k), b);
            }
        };
        let text = |p: &Pager| p.notes[0].text.clone();
        p.go((0, 9));
        keys(&mut p, &mut b, &["a"]);
        typed(&mut p, &mut b, "one two three\nfour");
        keys(&mut p, &mut b, &["Esc"]);
        // Back in normal mode, on the band, on the last character written.
        assert_eq!((p.mode(), p.band_spot()), (1, Some((0, 17))));
        b.clear();
        keys(&mut p, &mut b, &["x"]);
        assert_eq!(text(&p), "one two three\nfou");
        assert!(
            !String::from_utf8_lossy(&b).contains("\x1b]52"),
            "a delete leaves the clipboard alone"
        );
        keys(&mut p, &mut b, &["u"]);
        assert_eq!(text(&p), "one two three\nfour");
        keys(&mut p, &mut b, &["Ctrl+r", "u"]);
        assert_eq!(text(&p), "one two three\nfour");
        // Motions move in it as on the page; operators take them.
        keys(&mut p, &mut b, &["k", "0", "d", "w"]);
        assert_eq!(text(&p), "two three\nfour");
        keys(&mut p, &mut b, &["c", "w"]);
        assert_eq!(p.mode(), 2);
        typed(&mut p, &mut b, "2");
        keys(&mut p, &mut b, &["Esc"]);
        assert_eq!(text(&p), "2 three\nfour");
        keys(&mut p, &mut b, &["w", "d", "i", "w"]);
        assert_eq!(text(&p), "2 \nfour");
        keys(&mut p, &mut b, &["u", "d", "d"]);
        assert_eq!(text(&p), "four");
        assert_eq!(p.register, ("2 three".into(), true));
        keys(&mut p, &mut b, &["p"]);
        assert_eq!(text(&p), "four\n2 three");
        keys(&mut p, &mut b, &["A"]);
        typed(&mut p, &mut b, "!");
        keys(&mut p, &mut b, &["Esc", "O"]);
        typed(&mut p, &mut b, "zero");
        keys(&mut p, &mut b, &["Esc"]);
        assert_eq!(text(&p), "four\nzero\n2 three!");
        keys(&mut p, &mut b, &["D", "j", "0", "c", "c"]);
        typed(&mut p, &mut b, "two");
        keys(&mut p, &mut b, &["Esc", "k", "k", "x", "x", "x"]);
        assert_eq!(text(&p), "f\nzer\ntwo");
        // The page keeps its keys: x off a band is not deleting.
        assert_eq!(p.key_for(Act::Close), "ctrl-w");
        // Emptied, it goes once the cursor leaves its band.
        // r replaces, as many as counted, and is undone in one.
        let before = p.notes[0].text.clone();
        keys(&mut p, &mut b, &["0", "r", "Z"]);
        assert!(p.notes[0].text.starts_with('Z') && p.edit.is_none());
        // As vim, not past the line's end: "Z" has one to replace.
        keys(&mut p, &mut b, &["2", "r", "q"]);
        assert_eq!(p.notes[0].text, "Z\nzer\ntwo");
        keys(&mut p, &mut b, &["j", "0", "2", "r", "q"]);
        assert_eq!(p.notes[0].text, "Z\nqqr\ntwo");
        keys(&mut p, &mut b, &["u", "u"]);
        assert_eq!(p.notes[0].text, before);
        keys(&mut p, &mut b, &["3", "d", "d"]);
        assert!(p.notes.len() == 1 && text(&p).is_empty());
        let lead = p.band_rows[0][0].lead;
        assert_eq!(p.caret, (p.bands[0].0, lead), "where its text would start");
        keys(&mut p, &mut b, &["g", "g"]);
        assert!(p.notes.is_empty() && p.bands.is_empty());
    }

    #[test]
    fn visual_mode_in_a_band_keeps_to_it() {
        let mut p = pager(0, vec![]);
        p.src = "Ship the parser first.\n\nLast one.\n".into();
        (p.rows, p.cols) = (30, 50);
        let mut b = Vec::new();
        p.relayout(&mut b);
        p.notes.push(Note {
            quote: "parser".into(),
            text: "one two\nthree".into(),
            block: 0,
            nth: 0,
        });
        p.apply_notes();
        let (start, _, _) = p.bands[0];
        let keys = |p: &mut Pager, b: &mut Vec<u8>, ks: &[&str]| {
            for k in ks {
                p.key(press(k), b);
            }
        };
        p.go((start, 0));
        keys(&mut p, &mut b, &["0", "v", "e"]);
        assert_eq!(p.mode(), 3);
        assert!(
            p.selected_cols(start).is_some(),
            "the band's text shows selected"
        );
        keys(&mut p, &mut b, &["d"]);
        assert_eq!((p.notes[0].text.as_str(), p.mode()), (" two\nthree", 1));
        // j in a band's visual mode stays in the band.
        keys(&mut p, &mut b, &["V", "j", "j", "j"]);
        assert_eq!(p.caret.0, start + 1);
        keys(&mut p, &mut b, &["y"]);
        assert_eq!(p.register, (" two\nthree".into(), true));
        assert_eq!(p.notes[0].text, " two\nthree");
    }

    #[test]
    fn a_anywhere_on_the_sample() {
        let mut p = pager(0, vec![]);
        p.src = include_str!("../sample.md").into();
        (p.rows, p.cols) = (40, 80);
        let mut b = Vec::new();
        p.relayout(&mut b);
        // Such as on the heading's "?", which has no letters to find it by.
        let n = p.doc.lines.len();
        for i in 0..n {
            for c in [0, 1, 2, 3, 5, 8, 20, 60] {
                let mut q = pager(0, vec![]);
                q.src = p.src.clone();
                (q.rows, q.cols) = (40, 80);
                q.relayout(&mut b);
                if i >= q.doc.lines.len() {
                    continue;
                }
                q.go((i, c));
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    q.key(press("a"), &mut Vec::new());
                    q.key(press("Esc"), &mut Vec::new());
                }));
                assert!(r.is_ok(), "line {i} col {c}");
            }
        }
    }

    #[test]
    fn a_match_near_the_edge_keeps_the_cursor() {
        const PLAN: &str = "# Plan: faster sessions\n\n\
            Logins are slow because every request reads the session from disk.\n\n\
            ```mermaid\nflowchart LR\n  R[Request] --> S{Session in Postgres?}\n\
            \x20 S -->|yes| OK[Serve the page]\n  S -->|no| L[Ask to log in]\n```\n\n\
            ## Steps\n\n\
            1. Move sessions to Postgres, in an unlogged table.\n\
            2. Expire old sessions with a nightly job.\n\
            3. Drop the in-memory store once nothing reads it.\n\n\
            ## Risks\n\n\
            - The nightly job may lag behind under load.\n";
        // At any height, a match near the bottom edge stays where the cursor
        // is, and the view moves instead.
        for rows in 10..40 {
            let mut p = pager(0, vec![]);
            p.src = PLAN.into();
            (p.rows, p.cols) = (rows, 100);
            let mut b = Vec::new();
            p.relayout(&mut b);
            p.message.clear();
            let mut ks = vec!["/", "P", "o", "s", "t", "g", "r", "e", "s", ","];
            ks.extend(["Enter", "a", "W", "h", "y", "?", "Esc", "Esc"]);
            ks.extend(["/", "n", "i", "g", "h", "t", "l", "y", "Enter"]);
            for k in ks {
                p.key(press(k), &mut b);
            }
            // As a redraw does.
            p.keep_in_view();
            let line = p.doc.lines[p.caret.0].plain();
            assert!(line.contains("nightly"), "{rows} rows: {line:?}");
        }
    }

    #[test]
    fn a_restart_asks_the_new_mog_first() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("mog-test-take-over-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // Stand-ins for the mog installed, answering --resume ID --check.
        let mog = |name: &str, body: &str| {
            let f = dir.join(name);
            std::fs::write(&f, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
            f.to_string_lossy().into_owned()
        };
        let same = mog("same", "echo ok");
        assert_eq!(can_take_over(&same, "id"), Ok(()));
        let newer_format = mog(
            "older",
            "echo 'mog: --resume id: saved by a newer mog (format 2)' >&2; exit 1",
        );
        let why = can_take_over(&newer_format, "id").unwrap_err();
        assert_eq!(
            why,
            "the mog installed cannot take over: saved by a newer mog (format 2)"
        );
        let before_check = mog(
            "ancient",
            "echo \"error: unexpected argument '--check' found\" >&2; exit 2",
        );
        assert_eq!(
            can_take_over(&before_check, "id").unwrap_err(),
            "the mog installed is older than this one"
        );
        assert!(can_take_over(&dir.join("gone").to_string_lossy(), "id").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn quitting_does_not_lose_annotations_by_accident() {
        let mut p = pager(0, vec![]);
        p.src = "Ship the parser first.\n".into();
        (p.rows, p.cols) = (20, 60);
        let mut b = Vec::new();
        p.relayout(&mut b);
        // Nothing to lose: each quits at once.
        for keys in [&["q"][..], &["Z", "Z"], &["Z", "Q"], &["Ctrl+c"]] {
            let quit = keys.iter().map(|k| p.key(press(k), &mut b)).last();
            assert_eq!(quit, Some(true), "{keys:?}");
        }
        p.go((0, 9));
        for k in ["a", "W", "h", "y", "?", "Esc", "Esc"] {
            p.key(press(k), &mut b);
        }
        assert_eq!(p.all_notes(), 1);
        // q asks first; another key in between, and it asks again.
        assert!(!p.key(press("q"), &mut b));
        assert!(p.message.contains("1 unsent annotation"), "{}", p.message);
        assert!(!p.key(press("j"), &mut b) && !p.key(press("q"), &mut b));
        assert!(p.key(press("q"), &mut b), "q twice quits");
        // ZZ sends first, and stays if they cannot go: not opened by an agent.
        assert!(p.from.is_none());
        assert!(!p.key(press("Z"), &mut b) && !p.key(press("Z"), &mut b));
        assert!(p.message.contains("nowhere to send") && p.all_notes() == 1);
        // ZQ and ctrl-c quit at once.
        assert!(!p.key(press("Z"), &mut b) && p.key(press("Q"), &mut b));
        assert!(p.key(press("Ctrl+c"), &mut b));
    }

    #[test]
    fn annotations_copy_to_the_clipboard_as_they_would_be_pasted() {
        let mut p = pager(0, vec![]);
        p.src = "Ship the parser first.\n".into();
        (p.rows, p.cols) = (20, 60);
        let mut b = Vec::new();
        p.relayout(&mut b);
        p.key(press("Y"), &mut b);
        assert!(
            p.message.contains("no annotations to copy"),
            "{}",
            p.message
        );
        p.go((0, 9));
        for k in ["a", "W", "h", "y", "?", "Esc"] {
            p.key(press(k), &mut b);
        }
        // Not opened by an agent: sending says how to copy instead.
        p.key(press("Ctrl+S"), &mut b);
        assert!(p.message.contains("copies them"), "{}", p.message);
        b.clear();
        p.key(press("Y"), &mut b);
        let out = String::from_utf8_lossy(&b);
        let data = out
            .split("\x1b]52;c;")
            .nth(1)
            .and_then(|r| r.split('\x1b').next())
            .expect("an OSC 52 copy");
        let text = String::from_utf8(
            base64::engine::general_purpose::STANDARD
                .decode(data)
                .unwrap(),
        )
        .unwrap();
        assert!(
            text.starts_with("Annotations on ") && text.contains("Line 1:\n> parser\n\nWhy?"),
            "{text}"
        );
        assert!(
            p.message.contains("copied 1 annotation from 1 file"),
            "{}",
            p.message
        );
        assert_eq!(p.all_notes(), 1, "copied, still there to send");
    }

    #[test]
    fn deleted_annotations_come_back_with_u() {
        let mut p = pager(0, vec![]);
        p.src = "Ship the parser first.\n".into();
        (p.rows, p.cols) = (20, 60);
        let mut b = Vec::new();
        p.relayout(&mut b);
        p.key(press("D"), &mut b);
        assert!(p.message.contains("no annotations"), "{}", p.message);
        p.go((0, 9));
        for k in ["a", "W", "h", "y", "?", "Esc", "k"] {
            p.key(press(k), &mut b);
        }
        assert_eq!(p.all_notes(), 1);
        p.key(press("D"), &mut b);
        assert_eq!(p.all_notes(), 0);
        assert!(p.message.contains("deleted 1 annotation"), "{}", p.message);
        p.key(press("u"), &mut b);
        assert_eq!(p.notes[0].text, "Why?");
        p.key(press("Ctrl+r"), &mut b);
        assert_eq!(p.all_notes(), 0);
        p.key(press("u"), &mut b);
        p.key(press("Ctrl+D"), &mut b);
        assert_eq!(p.all_notes(), 0);
        p.key(press("u"), &mut b);
        assert_eq!(p.all_notes(), 1);
        // Emptied on its band, and left: dropped, and u brings it back.
        p.go_band(0, 0);
        for k in ["d", "d", "k"] {
            p.key(press(k), &mut b);
        }
        assert_eq!(p.all_notes(), 0);
        assert!(p.message.contains("brings it back"), "{}", p.message);
        p.key(press("u"), &mut b);
        assert_eq!(p.notes[0].text, "Why?");
    }

    #[test]
    fn hints_say_how_to_see_the_keys() {
        let mut p = pager(0, vec![]);
        p.src = "Ship the parser first.\n\nLast one.\n".into();
        (p.rows, p.cols) = (20, 80);
        let mut b = Vec::new();
        p.relayout(&mut b);
        let bottom = |p: &Pager| {
            let mut out = Vec::new();
            p.draw_bottom(&mut out);
            String::from_utf8_lossy(&out).into_owned()
        };
        // At the start, until a key; again after a key that does nothing.
        // A message comes first.
        assert!(!p.message.is_empty() && !bottom(&p).contains("/ shows"));
        p.message.clear();
        let k = p.keys.edit.first(Act::Help).unwrap();
        assert!(unstyled(&bottom(&p)).contains(&format!("{k} all keys")));
        assert!(!p.key(press("j"), &mut b) && !bottom(&p).contains(&k));
        assert!(!p.key(press("z"), &mut b) && bottom(&p).contains(&k));
        assert!(!p.key(press("k"), &mut b) && !bottom(&p).contains(&k));
        // Not for the first key of two, nor after a count.
        assert!(!p.key(press("g"), &mut b) && !bottom(&p).contains(&k));
        assert!(!p.key(press("g"), &mut b));
        // Narrow, shorter.
        p.hint = true;
        p.cols = 16;
        assert!(unstyled(&bottom(&p)).contains(&format!("{k} keys")));
        // While writing, the band's hint shortens to fit: words first, then
        // the new line, then the help key, keeping how to finish.
        for (w, want) in [
            (120, " Enter keep · shift-Enter new line · alt-/ all keys"),
            (48, " Enter keep · shift-Enter new line · alt-/ keys"),
            (30, " Enter keep · alt-/ keys"),
            (16, " Enter keep"),
        ] {
            let got = p.edit_hint(w).replace(['\u{1}', '\u{2}'], "");
            assert_eq!(got, want.replace("alt-/", &k), "{w}");
        }
        // Keys stand out from the words around them.
        let hint = crate::layout::hint_cells(&p.edit_hint(16), &Style::default());
        assert!(hint.iter().any(|c| c.s == "E" && c.st.key && !c.st.dim));
        assert!(hint.iter().any(|c| c.s == "k" && c.st.dim && !c.st.key));
        // The cursor: a block to move with, a bar to write with.
        p.cols = 80;
        p.relayout(&mut b);
        let mut out = Vec::new();
        p.draw(&mut out);
        assert!(
            String::from_utf8_lossy(&out).contains("\x1b[2 q"),
            "a block"
        );
        p.go((0, 9));
        assert!(!p.key(press("a"), &mut b) && p.edit.is_some());
        let mut out = Vec::new();
        p.draw(&mut out);
        let out = String::from_utf8_lossy(&out);
        assert!(
            out.contains("\x1b[6 q") && !out.contains("\x1b[2 q"),
            "a bar"
        );
        assert_eq!(p.writing_at().map(|a| a.0), Some(p.bands[0].0));
    }

    #[test]
    fn help_starts_with_the_keys_in_force() {
        let mut p = pager(0, vec![]);
        p.src = "Ship the parser first.\n\nLast one.\n".into();
        (p.rows, p.cols) = (30, 50);
        let mut b = Vec::new();
        p.relayout(&mut b);
        let first = |p: &Pager| {
            let titles = [
                "Moving",
                "On an annotation's band",
                "Writing an annotation",
                "Searching and selecting",
            ];
            p.help_lines()
                .iter()
                .map(|l| l.iter().map(|c| c.s.as_str()).collect::<String>())
                .find_map(|t| {
                    let t = t.trim().trim_start_matches('●').trim();
                    titles.into_iter().find(|&x| t == x)
                })
                .unwrap_or_default()
        };
        // Whether a section's title is dimmed, not in force.
        let dimmed = |p: &Pager, title: &str| {
            p.help_lines()
                .into_iter()
                .find(|l| {
                    let t: String = l.iter().map(|c| c.s.as_str()).collect();
                    t.trim_start_matches("● ") == title
                })
                .is_some_and(|l| l.last().is_some_and(|c| c.st.dim))
        };
        assert!(!p.key(press("F1"), &mut b) && p.help);
        assert_eq!(first(&p), "Moving");
        // Longer than the pane, it shows where the view is, as the page does.
        let mut out = Vec::new();
        p.draw_help(&mut out);
        let out = String::from_utf8_lossy(&out);
        assert!(out.contains('━') && out.contains('─'), "a gauge");
        assert!(!dimmed(&p, "Moving") && !dimmed(&p, "Files"));
        assert!(dimmed(&p, "Writing an annotation") && dimmed(&p, "On an annotation's band"));
        assert!(!p.key(press("Esc"), &mut b) && !p.help);
        p.go((0, 9));
        assert!(!p.key(press("a"), &mut b) && p.edit.is_some());
        // While writing, ? is typed; F1 and Alt+/ show the keys.
        assert!(!p.key(press("?"), &mut b) && !p.help);
        assert!(!p.key(press("Alt+/"), &mut b) && p.help);
        assert_eq!(first(&p), "Writing an annotation");
        assert!(dimmed(&p, "Moving") && !dimmed(&p, "Writing an annotation"));
        assert!(!dimmed(&p, "Mouse"));
        let marked = p
            .help_lines()
            .into_iter()
            .find(|l| l.first().is_some_and(|c| c.st.mode == 2));
        let marked: String = marked.unwrap().iter().map(|c| c.s.as_str()).collect();
        assert_eq!(marked, "● Writing an annotation", "marked as the mode is");
        assert!(!p.key(press("Esc"), &mut b) && !p.help && p.edit.is_some());
        assert!(!p.key(press("Esc"), &mut b) && p.band_spot().is_some());
        assert!(!p.key(press("?"), &mut b) && p.help);
        assert_eq!(first(&p), "On an annotation's band");
        assert!(!dimmed(&p, "On an annotation's band") && !dimmed(&p, "Moving"));
        assert!(!p.key(press("Esc"), &mut b));
        assert!(!p.key(press("v"), &mut b) && !p.key(press("?"), &mut b));
        assert_eq!(first(&p), "Searching and selecting");
    }

    #[test]
    fn comments_open_under_the_text_and_follow_the_view() {
        let mut p = pager(0, vec![]);
        p.src =
            "First paragraph here.\n\nShip the **parser** first, then the cache.\n\nLast one.\n"
                .into();
        (p.rows, p.cols) = (30, 40);
        let mut b = Vec::new();
        p.relayout(&mut b);
        let line = |p: &Pager, t: &str| {
            p.doc
                .lines
                .iter()
                .position(|l| l.plain().contains(t))
                .unwrap()
        };
        let ship = line(&p, "Ship");
        let m = |button, col, row, release| Mouse {
            button,
            col,
            row,
            release,
        };
        // Nothing selected, and no word under the cursor: a only explains.
        let blank = (0..ship)
            .rev()
            .find(|&i| p.doc.lines[i].plain().trim().is_empty());
        p.go((blank.unwrap(), 0));
        assert!(!p.key(press("a"), &mut b));
        assert!(p.edit.is_none() && p.message.contains("select"));
        p.mouse(m(0, 9, ship, false), &mut b);
        p.mouse(m(32, 14, ship, false), &mut b);
        p.mouse(m(0, 14, ship, true), &mut b);
        assert!(!p.key(press("a"), &mut b));
        assert_eq!(p.notes[0].quote, "parser");
        assert_eq!(
            (p.bands.len(), p.bands[0].0),
            (1, ship + 1),
            "a band under the line"
        );
        assert!(
            p.doc.lines[ship + 1].plain().contains("Enter keep"),
            "with a hint: {}",
            p.doc.lines[ship + 1].plain()
        );
        // Shift+Enter starts a line, as in a chat; Enter keeps it and goes
        // back to the page.
        assert_eq!(p.mode(), 2);
        for k in [
            "h",
            "i",
            "Shift+Enter",
            "y",
            "o",
            "Left",
            "Backspace",
            "Enter",
        ] {
            assert!(!p.key(press(k), &mut b));
        }
        assert!(p.edit.is_none());
        assert_eq!(p.notes[0].text, "hi\no");
        assert_eq!(p.bands, [(ship + 1, 2, 0)]);
        assert!(p.doc.lines[ship + 1].band && p.doc.lines[ship + 1].plain().contains("hi"));
        assert_eq!(
            p.noted,
            [((ship, 10), (ship, 15))],
            "moved along by the number"
        );
        // Numbered, after the text and at the start of its band.
        assert!(p.doc.lines[ship].plain().contains("the ¹parser first"));
        assert!(p.doc.lines[ship + 1].plain().starts_with(" ¹ hi"));
        assert_eq!(
            current_text(&p.doc.lines[ship].cells, 0, 99).0,
            "Ship the parser first, then the cache."
        );
        assert!(p.message.contains("ctrl-shift-s pastes"));
        // Hidden, the text closes up but stays tinted; the cursor stays on
        // its text.
        p.go((line(&p, "Last"), 0));
        assert!(!p.key(press("Ctrl+a"), &mut b));
        assert!(p.bands.is_empty() && p.noted.len() == 1);
        assert_eq!(line(&p, "Last"), ship + 2);
        assert_eq!(p.caret.0, ship + 2);
        assert!(!p.key(press("Ctrl+a"), &mut b));
        assert_eq!(p.caret.0, line(&p, "Last"));
        // In the source view, under the source line.
        assert!(!p.key(press("s"), &mut b));
        let src_ship = line(&p, "**¹parser**");
        assert_eq!(p.bands, [(src_ship + 1, 2, 0)]);
        assert!(!p.key(press("s"), &mut b));
        // Clicking the band edits it; Esc keeps what is typed.
        p.mouse(m(0, 3, ship + 1, false), &mut b);
        p.mouse(m(0, 3, ship + 1, true), &mut b);
        assert_eq!(p.edit.as_ref().map(|e| e.note), Some(0));
        assert!(!p.key(press("x"), &mut b));
        assert!(!p.key(press("Esc"), &mut b));
        assert_eq!(p.notes[0].text, "hi\nox");
        // a on its text edits it too; the shell's keys edit.
        p.go((ship, 12));
        assert!(!p.key(press("a"), &mut b));
        assert_eq!(p.edit.as_ref().map(|e| e.note), Some(0));
        for k in ["Ctrl+w", "o", "Alt+Left", "Right", "!", "Up", "Ctrl+e", "?"] {
            assert!(!p.key(press(k), &mut b));
        }
        assert!(!p.key(press("Esc"), &mut b));
        assert_eq!(p.notes[0].text, "hi?\no!");
        // In visual mode the cursor passes over the band.
        p.go((ship, 0));
        assert!(!p.key(press("V"), &mut b) && !p.key(press("j"), &mut b));
        let past = p.bands[0].0 + p.bands[0].1;
        assert_eq!(p.caret.0, past, "the blank line after the band");
        assert!(!p.selected_text().contains("hi?"));
        assert!(!p.key(press("Esc"), &mut b));
        // In normal mode it stops there, and a edits it; kept empty, it goes.
        p.go((ship, 0));
        assert!(!p.key(press("j"), &mut b) && p.caret.0 == ship + 1);
        assert!(!p.key(press("a"), &mut b));
        for k in ["Ctrl+u", "Up", "Ctrl+k", "Ctrl+k", "Ctrl+k"] {
            assert!(!p.key(press(k), &mut b));
        }
        assert!(!p.key(press("Esc"), &mut b));
        assert!(p.notes.is_empty() && p.bands.is_empty() && p.noted.is_empty());
        // Nowhere to send without an opener.
        assert!(!p.key(press("Ctrl+S"), &mut b));
        assert!(p.message.contains("no annotations"));
    }

    #[test]
    fn changes_since_the_last_read() {
        let mut p = pager(0, vec![]);
        p.cols = 40;
        p.rows = 10;
        p.old = "One.\n\nTwo.\n\nThree.\n".into();
        p.src = "One.\n\nTwo, changed.\n\nThree.\n\nFour.\n".into();
        p.announce = true;
        let mut b = Vec::new();
        p.relayout(&mut b);
        assert_eq!(p.change_at.len(), 2, "{:?}", p.doc.lines);
        assert!(p.message.starts_with("2 changes"), "{}", p.message);
        assert!(!p.key(press(")"), &mut b));
        assert_eq!(p.message, "change 1 of 2");
        assert!(!p.key(press(")"), &mut b));
        assert_eq!(p.message, "change 2 of 2");
        // Hidden, then shown again.
        assert!(!p.key(press("Alt+d"), &mut b) && p.change_at.is_empty());
        assert!(!p.key(press("Alt+d"), &mut b) && p.change_at.len() == 2);
        // Read: nothing is marked any more.
        assert!(!p.key(press("Alt+s"), &mut b));
        assert!(p.change_at.is_empty() && p.old == p.src);
        let marked = p.doc.lines.iter().flat_map(|l| &l.cells);
        assert!(!marked.clone().any(|c| c.st.added || c.st.removed));
    }

    #[test]
    fn copies_the_text_as_it_is_now() {
        let row = |s: &str, removed: bool| {
            cells(
                s,
                &Style {
                    removed,
                    ..Style::default()
                },
            )
        };
        let mut cs = row("the ", false);
        cs.extend(row("fast", true));
        cs.extend(row(" slow parser", false));
        assert_eq!(current_text(&cs, 0, 99), ("the slow parser".into(), true));
        let gone = row("all of it", true);
        assert_eq!(current_text(&gone, 0, 99), (String::new(), true));
    }

    #[test]
    fn source_toggle_keeps_place() {
        let mut p = pager(0, vec![]);
        p.src = (0..40).map(|i| format!("Paragraph {i}.\n\n")).collect();
        let mut b = Vec::new();
        p.relayout(&mut b);
        p.top = 20; // block 10 on the page
        p.key(press("s"), &mut b);
        assert!(p.source);
        assert_eq!(p.doc.lines[p.top].plain(), "Paragraph 10.");
        p.key(press("s"), &mut b);
        assert!(!p.source);
        assert_eq!(p.doc.lines[p.top].plain(), "Paragraph 10.");
    }

    #[test]
    fn highlights_matches() {
        let ln = Line {
            cells: cells("Ab ab x", &Style::default()),
            ..Line::default()
        };
        let marks: String = highlight(&ln, "AB", Some(3))
            .cells
            .iter()
            .map(|c| (b'0' + c.st.found) as char)
            .collect();
        assert_eq!(marks, "1102200");
    }

    #[test]
    fn search_steps_through_matches() {
        let mut p = pager(0, vec![]);
        p.doc.lines = ["a x a", "b", "x a"]
            .iter()
            .map(|t| Line {
                cells: cells(t, &Style::default()),
                ..Line::default()
            })
            .collect();
        p.query = "a".into();
        let mut seen = Vec::new();
        for _ in 0..4 {
            p.search(1);
            seen.push(p.matched.unwrap());
        }
        // From the cursor, as vim: not the match it is on.
        assert_eq!(seen, [(0, 4), (2, 2), (0, 0), (0, 4)]);
        assert_eq!(p.caret, (0, 4), "the cursor goes along");
        assert_eq!(p.search_status(), "\"a\" 2/3");
        p.search(-1);
        assert_eq!(p.matched, Some((0, 0)));
        p.search(-1);
        assert_eq!(p.matched, Some((2, 2)));
    }

    #[test]
    fn vim_keys() {
        let mut p = pager(100, vec![]);
        p.rows = 24;
        let mut b = Vec::new();
        let (last, body) = (99, p.body());
        // Up half a page from the end, and the margin the view keeps.
        let half = body / 2 + p.margin();
        // The cursor moves; the view follows it, a margin away.
        for (keys, line) in [
            (&["j", "j"][..], 2),
            (&["5", "j"], 7),
            (&["k"], 6),
            (&["g", "g"], 0),
            (&["G"], last),
            (&["g", "Z", "G"], last),
            (&["Ctrl+u"], last - half),
            (&["1", "0", "k"], last - half - 10),
        ] {
            for k in keys {
                assert!(!p.key(press(k), &mut b));
            }
            assert_eq!(p.caret.0, line, "{keys:?}");
            assert!((p.top..p.top + body).contains(&line), "{keys:?} in view");
        }
        // Ctrl-e scrolls the view alone, until the cursor must go along.
        assert!(!p.key(press("g"), &mut b) && !p.key(press("g"), &mut b));
        assert!(!p.key(press("Ctrl+e"), &mut b));
        p.keep_in_view();
        assert_eq!((p.top, p.caret.0), (1, 1 + p.margin()));
        // Keys of a command not done show, as vim's showcmd.
        assert!(!p.key(press("2"), &mut b) && !p.key(press("g"), &mut b));
        assert_eq!(p.pending, "2g");
        assert!(!p.key(press("g"), &mut b) && p.pending.is_empty());
        // A help taller than the pane scrolls; other keys close it.
        let rows = p.rows;
        p.rows = 10;
        assert!(!p.key(press("?"), &mut b) && p.help);
        assert!(!p.key(press("j"), &mut b) && p.help && p.help_top == 1);
        // The wheel scrolls the keys and never closes them; a click does.
        let wheel = |button| Mouse {
            button,
            col: 0,
            row: 0,
            release: false,
        };
        assert!(!p.mouse(wheel(65), &mut b) && p.help && p.help_top == 4);
        assert!(!p.mouse(wheel(64), &mut b) && p.help && p.help_top == 1);
        assert!(!p.mouse(wheel(64), &mut b) && p.help && p.help_top == 0);
        assert!(!p.mouse(wheel(35), &mut b) && p.help, "a move");
        assert!(!p.key(press("G"), &mut b) && !p.help && p.help_top == 0);
        p.rows = rows;
        assert!(!p.key(press("?"), &mut b) && p.help);
        assert!(
            !p.key(press("q"), &mut b) && !p.help,
            "q closes the help first"
        );
        assert!(!p.key(press("Z"), &mut b) && p.key(press("Z"), &mut b));
    }

    #[test]
    fn help_in_sections_and_searched() {
        let mut p = pager(10, vec![]);
        (p.rows, p.cols) = (60, 80);
        let mut b = Vec::new();
        let text = |p: &Pager| {
            p.help_lines()
                .iter()
                .map(|l| l.iter().map(|c| c.s.as_str()).collect::<String>())
                .collect::<Vec<_>>()
        };
        assert!(!p.key(press("?"), &mut b) && p.help);
        let all = text(&p);
        for title in [
            "Moving",
            "Annotations",
            "In the file list",
            "Writing an annotation",
            "Mouse",
        ] {
            assert!(
                all.iter().any(|l| l.trim_start_matches("● ") == title),
                "{title}"
            );
        }
        // / filters as it is typed, by key, description or heading.
        for k in ["/", "r", "e", "v", "i", "e", "w"] {
            assert!(!p.key(press(k), &mut b));
        }
        let found = text(&p);
        assert!(
            found.iter().any(|l| l.contains("done reviewing")),
            "{found:?}"
        );
        assert!(!found.iter().any(|l| l.contains("scroll down")));
        assert!(
            found.iter().any(|l| l == "Annotations"),
            "under its heading"
        );
        // Enter keeps the filter; Esc clears it; the help stays.
        assert!(!p.key(press("Enter"), &mut b) && !p.help_typing && p.help);
        assert_eq!(p.help_query, "review");
        assert!(!p.key(press("Esc"), &mut b) && p.help && p.help_query.is_empty());
        for k in ["/", "x", "y", "z", "q", "Enter"] {
            assert!(!p.key(press(k), &mut b));
        }
        assert!(text(&p).iter().any(|l| l.contains("No keys match")));
        assert!(!p.key(press("q"), &mut b) && !p.help && p.help_query.is_empty());
    }
}
