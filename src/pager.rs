//! The interactive pager.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use base64::Engine;
use image::RgbaImage;
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM, SIGWINCH};

use crate::images::{decode_image, image_key, local_image};
use crate::jobs::Jobs;
use crate::layout::{
    Frag, Hooks, Layouter, Line, Placed, Style, block_starts, cells, source_frag, width,
};
use crate::mermaid::{self, Theme};
use crate::raster::{Heads, Img, MERMAID_SCALE, Rgb, dark, fit, hex, scaled};
use crate::term::{Decoder, Event, Mouse, Tty, is_da1, parse_cell_size, parse_color};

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

const HELP: &[(&str, &str)] = &[
    ("j k ↓ ↑ Enter", "scroll a line"),
    ("ctrl-e ctrl-y", "scroll a line"),
    ("ctrl-d ctrl-u d u", "scroll half a page"),
    ("ctrl-f ctrl-b f b", "scroll a page"),
    ("Space PgDn PgUp", "scroll a page"),
    ("gg Home", "go to the start"),
    ("G End", "go to the end"),
    ("/ n N", "search, next and previous match"),
    ("drag", "select; letting go copies"),
    ("Esc", "clear the search highlight and selection"),
    ("s", "switch between the page and its Markdown source"),
    ("r", "reload the file"),
    ("ctrl-l", "redraw the screen"),
    ("?", "show this help"),
    ("q ZZ", "quit"),
];

pub enum Msg {
    Input(Event),
    Signal(i32),
    /// A background job finished.
    Jobs,
}

/// Turns document parts into pictures and remembers what the terminal holds.
pub struct Gfx {
    pub heads: Rc<Heads>,
    pub jobs: Jobs,
    /// Resolves relative image paths.
    pub dir: PathBuf,
    pub theme: String,
    pub images: bool,

    cw: usize,
    ch: usize,
    reply_cell: Option<(usize, usize)>,
    fg: Rgb,
    bg: Rgb,
    fg_ok: bool,
    bg_ok: bool,
    kitty: bool,

    imgs: HashMap<String, Rc<Img>>,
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
            cw: 0,
            ch: 0,
            reply_cell: None,
            fg: [0; 3],
            bg: [0; 3],
            fg_ok: false,
            bg_ok: false,
            kitty: false,
            imgs: HashMap::new(),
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

    /// Fits decoded pixels into the pane as one picture.
    fn picture_frag(
        &mut self,
        key: &str,
        px: Arc<RgbaImage>,
        scale: f32,
        w: usize,
        text: &str,
    ) -> Frag {
        let (cw, ch, bg) = (self.cw, self.ch, self.bg);
        let (dw, dh, cols, rows) = fit(px.width(), px.height(), scale, w, cw, ch);
        let key = format!("{key}\n{w} {cw} {ch} {}", hex(bg));
        let im = self.image(key, move || {
            scaled(&px, dw, dh, (cols * cw) as u32, (rows * ch) as u32, bg)
        });
        Frag::image(rows, cols, im, text)
    }
}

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
        let im = self.image(key, move || heads.draw(&p, cw, ch, fg, bg));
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
        });
        Some(f)
    }

    fn diagram(&mut self, src: &str, w: usize) -> Result<Frag, String> {
        let theme = self.mermaid_theme();
        let key = format!("m\n{}\n{src}", theme.key());
        let owned = src.to_string();
        match self.jobs.get(&key, move || mermaid::render(&owned, &theme)) {
            None => Err("rendering diagram…".into()),
            Some(Err(e)) => Err(format!("mermaid: {e}")),
            Some(Ok(px)) => Ok(self.picture_frag(&key, px, MERMAID_SCALE, w, src)),
        }
    }

    fn picture(&mut self, dest: &str, alt: &str, w: usize) -> Result<Frag, String> {
        let Some(path) = local_image(dest, &self.dir) else {
            return Err(String::new()); // remote images are not fetched
        };
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let key = image_key(&path).map_err(|e| format!("image {name}: {e}"))?;
        match self.jobs.get(&key, move || decode_image(&path)) {
            None => Err("loading image…".into()),
            Some(Err(e)) => Err(format!("image {name}: {e}")),
            Some(Ok(px)) => Ok(self.picture_frag(&key, px, 1.0, w, alt)),
        }
    }
}

pub struct Pager {
    tty: Option<Arc<Tty>>,
    load: Box<dyn Fn() -> Result<String, String>>,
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
    dragging: bool,
    /// Show the Markdown source instead of the rendered page.
    source: bool,
    /// Whether selection tints are placed over pictures.
    tinted: bool,
    message: String,
    help: bool,
    count: Option<usize>,
    pending: Option<char>,
}

/// Leaves the alternate screen even if the pager panics.
struct Screen(Arc<Tty>);

impl Drop for Screen {
    fn drop(&mut self) {
        let _ = self.0.write(
            b"\x1b[0m\x1b[?2026l\x1b[?25h\x1b[?2031l\x1b[?1006l\x1b[?1002l\x1b[?1000l\x1b[?1049l",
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
    pub fn new(load: Box<dyn Fn() -> Result<String, String>>, src: String, gfx: Gfx) -> Pager {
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
            dragging: false,
            source: false,
            tinted: false,
            message: String::new(),
            help: false,
            count: None,
            pending: None,
        }
    }

    /// Reloads the document whenever `path` changes.
    pub fn watch(&mut self, path: PathBuf) {
        let stamp = stamp(&path);
        self.watch = Some((path, stamp));
    }

    fn file_changed(&mut self) -> bool {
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
        tty.write(b"\x1b[?1049h\x1b[?1000h\x1b[?1002h\x1b[?1006h\x1b[?2031h\x1b[2J")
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

        let result = self.event_loop(&tty, &rx);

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
        loop {
            match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(Msg::Input(Event::Reply(r))) if is_da1(&r) => break,
                Ok(Msg::Input(Event::Reply(r))) => self.reply(&r),
                Ok(Msg::Input(Event::Key(k))) => early.push(k),
                Ok(Msg::Signal(s)) if s != SIGWINCH => return Ok(()),
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => return Err("terminal closed".into()),
            }
        }

        self.measure();
        let mut b = Vec::new();
        self.relayout(&mut b);
        for k in early {
            if self.key(&k, &mut b) {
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
            let next = [st.settle, st.recheck, Some(poll)]
                .into_iter()
                .flatten()
                .min()
                .unwrap();
            match rx.recv_timeout(next.saturating_duration_since(Instant::now())) {
                Ok(m) => self.handle(m, &mut st, &mut b),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
            }
            // Drain pending input first so held keys do not queue up frames.
            while let Ok(m) = rx.try_recv() {
                self.handle(m, &mut st, &mut b);
            }
            if st.quit {
                return Ok(());
            }
            let now = Instant::now();
            if st.settle.is_some_and(|t| t <= now) {
                st.settle = None;
                st.recheck = Some(now + Duration::from_millis(250));
                // A tab created in the background may only now have real colours.
                b.extend_from_slice(COLOR_QUERY.as_bytes());
                st.resized |= self.measure();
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
                st.quit |= self.key(&k, b);
                st.redraw = true;
            }
            Msg::Input(Event::Mouse(m)) => {
                self.mouse(m, b);
                st.redraw = true;
            }
            // Mode 2031: the terminal switched between dark and light.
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
            Msg::Jobs => st.relayout = true,
            Msg::Signal(SIGWINCH) => st.settle = Some(Instant::now() + Duration::from_millis(70)),
            Msg::Signal(_) => st.quit = true,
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
        let (mut anchor, mut delta) = (0, 0);
        if let Some(ln) = self.doc.lines.get(self.top) {
            anchor = ln.src;
            delta = self.doc.lines[..self.top]
                .iter()
                .rev()
                .take_while(|l| l.src == anchor)
                .count();
        }
        let hooks: Option<&mut dyn Hooks> = if self.gfx.on() {
            Some(&mut self.gfx)
        } else {
            None
        };
        self.sel = None; // positions refer to the old layout
        self.dragging = false;
        let w = self.cols.max(1);
        self.doc = if self.source {
            source_frag(&self.src, w)
        } else {
            Layouter {
                src: &self.src,
                hooks,
            }
            .layout(w)
        };
        self.matched = None;
        self.top = 0;
        if let Some(i) = self.doc.lines.iter().position(|l| l.src == anchor) {
            let same = self.doc.lines[i..]
                .iter()
                .take_while(|l| l.src == anchor)
                .count();
            self.top = i + delta.min(same.saturating_sub(1));
        }
        self.clamp();

        let used: HashSet<u32> = self.doc.images.iter().map(|p| p.img.id).collect();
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

    fn bottom_line(&self) -> bool {
        self.typing || !self.message.is_empty() || self.hl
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

    fn visible(&self, p: &Placed) -> bool {
        p.line < self.top + self.body() && p.line + p.rows > self.top
    }

    fn draw(&mut self, b: &mut Vec<u8>) {
        if self.help {
            return self.draw_help(b);
        }
        // Upload before starting the synchronized frame, so it stays short.
        for p in &self.doc.images {
            if self.visible(p) && !p.img.sent.get() {
                p.img.transmit(b);
            }
        }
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
            let i = self.top + y;
            if y >= self.body() || i >= self.doc.lines.len() {
                continue;
            }
            let line = &self.doc.lines[i];
            let mut shown = Cow::Borrowed(line);
            if self.hl {
                let current = self.matched.filter(|m| m.0 == i).map(|m| m.1);
                shown = Cow::Owned(highlight(&shown, &self.query, current));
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
        for id in self.placed.difference(&now) {
            let _ = write!(b, "\x1b_Ga=d,d=i,q=2,i={id},p=1\x1b\\");
        }
        self.placed = now;
        self.draw_selected_pictures(b);
        self.draw_bottom(b);
        // The cursor rests on the current match, as in vim.
        if let Some((line, col)) = self.matched.filter(|_| self.hl && !self.typing)
            && line >= self.top
            && line < self.top + self.body()
            && !self.in_picture(line)
        {
            let _ = write!(b, "\x1b[{};{}H\x1b[?25h", line - self.top + 1, col + 1);
        }
        b.extend_from_slice(b"\x1b[?2026l");
    }

    fn draw_bottom(&self, b: &mut Vec<u8>) {
        if !self.bottom_line() {
            return;
        }
        let (text, st) = if self.typing {
            (format!("/{}", self.query), Style::default())
        } else if self.message.is_empty() {
            (self.search_status(), Style::default())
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
        if self.typing {
            // Keep the end of a long query, where the cursor is, in view.
            while width(&cs) >= self.cols && cs.len() > 1 {
                cs.remove(1);
            }
        }
        let _ = write!(b, "\x1b[{};1H\x1b[0m\x1b[K", self.rows);
        self.write_line(
            b,
            &Line {
                cells: cs,
                ..Line::default()
            },
            self.cols.saturating_sub(1),
        );
        if self.typing {
            b.extend_from_slice(b"\x1b[?25h");
        }
    }

    /// Clears the screen. Rex may drop pictures along with their
    /// placements, so all of them are sent again when next shown.
    fn clear(&mut self, b: &mut Vec<u8>) {
        b.extend_from_slice(b"\x1b[2J");
        self.placed.clear();
        for im in self.gfx.imgs.values() {
            im.sent.set(false);
        }
    }

    fn draw_help(&mut self, b: &mut Vec<u8>) {
        b.extend_from_slice(b"\x1b[?2026h\x1b[?25l\x1b[0m");
        self.clear(b);
        let key_w = HELP
            .iter()
            .map(|(k, _)| cells(k, &Style::default()).len())
            .max()
            .unwrap_or(0);
        let accent = Style {
            bold: true,
            accent: true,
            ..Style::default()
        };
        let mut lines = vec![cells("mog keys", &accent), vec![]];
        for (k, what) in HELP {
            let mut ln = cells(
                &format!("{k:key_w$}   "),
                &Style {
                    bold: true,
                    ..Style::default()
                },
            );
            ln.extend(cells(what, &Style::default()));
            lines.push(ln);
        }
        lines.push(vec![]);
        lines.push(cells(
            "Counts work as in vim, as in 5j or 3ctrl-d.",
            &Style {
                dim: true,
                ..Style::default()
            },
        ));
        lines.push(cells(
            "Press any key to go back.",
            &Style {
                dim: true,
                ..Style::default()
            },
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

    fn write_line(&self, b: &mut Vec<u8>, ln: &Line, w: usize) {
        let mut cur = Style::default();
        let mut used = 0;
        for c in &ln.cells {
            if used + c.w > w {
                break;
            }
            if c.st != cur {
                self.sgr(b, &cur, &c.st);
                cur = c.st.clone();
            }
            b.extend_from_slice(c.s.as_bytes());
            used += c.w;
        }
        let fill = ln.fill_w.min(w).saturating_sub(used);
        if ln.fill && fill > 0 {
            let code = Style {
                code: true,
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
            (to.mark, ";7"),
            (to.found == 1, ";30;43"),
            (to.found == 2, ";1;97;41"),
            (to.accent, ";36"),
        ] {
            if on {
                b.extend_from_slice(code.as_bytes());
            }
        }
        if let Some(i) = to.fg {
            let _ = match i {
                0..8 => write!(b, ";{}", 30 + i),
                8..16 => write!(b, ";{}", 90 + i - 8),
                _ => write!(b, ";38;5;{i}"),
            };
        }
        if to.code {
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
        b.push(b'm');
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
            None if dir > 0 => (self.top.min(n - 1), -1),
            None => (self.top.min(n - 1), 0),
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
            if i < self.top || i >= self.top + self.body() {
                self.top = i.saturating_sub(self.body() / 3);
                self.clamp();
            }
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
        let touched: Vec<(usize, usize, usize, usize)> = match self.selection() {
            Some((s, e)) => self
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
            None => Vec::new(),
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

    /// The selection in order, start first.
    fn selection(&self) -> Option<((usize, usize), (usize, usize))> {
        let (a, h) = self.sel?;
        (a != h).then(|| if a <= h { (a, h) } else { (h, a) })
    }

    /// The selected columns of document line `i`, inclusive.
    fn selected_cols(&self, i: usize) -> Option<(usize, usize)> {
        let (s, e) = self.selection()?;
        if i < s.0 || i > e.0 {
            return None;
        }
        let from = if i == s.0 { s.1 } else { 0 };
        let to = if i == e.0 { e.1 } else { usize::MAX };
        Some((from, to))
    }

    /// The document position under a mouse report.
    fn position(&self, m: Mouse) -> (usize, usize) {
        let last = self.doc.lines.len().saturating_sub(1);
        ((self.top + m.row).min(last), m.col)
    }

    fn mouse(&mut self, m: Mouse, b: &mut Vec<u8>) {
        if self.help {
            if !m.release {
                self.key("esc", b);
            }
            return;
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
            0 if !m.release => {
                self.message.clear();
                let pos = self.position(m);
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
                if self.selection().is_none() {
                    self.sel = None; // a click
                    return;
                }
                let text = self.selected_text();
                let data = base64::engine::general_purpose::STANDARD.encode(&text);
                let _ = write!(b, "\x1b]52;c;{data}\x1b\\");
                let n = text.lines().count();
                self.message = format!("copied {n} line{}", if n == 1 { "" } else { "s" });
            }
            _ => {}
        }
    }

    /// The selected text. A picture with text of its own, such as a
    /// diagram, gives that text once; blank rows under pictures are left out.
    fn selected_text(&self) -> String {
        let Some((s, e)) = self.selection() else {
            return String::new();
        };
        let mut out: Vec<String> = Vec::new();
        let mut pictures = HashSet::new();
        for i in s.0..=e.0 {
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
            let mut col = 0;
            let mut text = String::new();
            for c in &self.doc.lines[i].cells {
                if col >= from && col <= to {
                    text.push_str(&c.s);
                }
                col += c.w;
            }
            let text = text.trim_end().to_string();
            if pic.is_some() && text.is_empty() {
                continue;
            }
            out.push(text);
        }
        out.join("\n")
    }

    /// Handles a key press and reports whether to quit.
    fn key(&mut self, k: &str, b: &mut Vec<u8>) -> bool {
        if self.help {
            self.help = false;
            self.drawn_top = None;
            self.clear(b);
            return false;
        }
        self.message.clear();
        if self.typing {
            match k {
                "enter" => {
                    self.typing = false;
                    self.matched = None;
                    self.search(1);
                }
                "esc" | "ctrl-c" => self.typing = false,
                "backspace" => {
                    if self.query.pop().is_none() {
                        self.typing = false;
                    }
                }
                _ if k.chars().count() == 1 => self.query.push_str(k),
                _ => {}
            }
            self.clamp();
            return false;
        }
        if let Some(d) = k.parse::<usize>().ok().filter(|_| k.len() == 1)
            && (d > 0 || self.count.is_some())
        {
            self.count = Some((self.count.unwrap_or(0) * 10 + d).min(99_999));
            return false;
        }
        let n = self.count.take().unwrap_or(1) as isize;
        let pending = self.pending.take();
        let page = self.body().saturating_sub(2).max(1) as isize;
        let half = (self.body() / 2).max(1) as isize;
        match k {
            "q" | "ctrl-c" => return true,
            "Z" if pending == Some('Z') => return true,
            "g" if pending == Some('g') => self.top = 0,
            "g" | "Z" => self.pending = k.chars().next(),
            "j" | "down" | "enter" | "ctrl-e" | "ctrl-n" => self.scroll(n),
            "k" | "up" | "ctrl-y" | "ctrl-p" => self.scroll(-n),
            " " | "f" | "ctrl-f" | "pgdn" => self.scroll(n * page),
            "b" | "ctrl-b" | "pgup" => self.scroll(-n * page),
            "d" | "ctrl-d" => self.scroll(n * half),
            "u" | "ctrl-u" => self.scroll(-n * half),
            "home" => self.top = 0,
            "G" | "end" => self.top = self.doc.lines.len(),
            "/" => {
                self.typing = true;
                self.query.clear();
            }
            "n" => self.search(1),
            "N" => self.search(-1),
            "?" => self.help = true,
            "esc" => {
                self.hl = false;
                self.matched = None;
                self.sel = None;
            }
            "ctrl-l" => self.clear(b),
            "r" => self.reload(b),
            "s" => self.toggle_source(b),
            _ => {}
        }
        self.clamp();
        false
    }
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
fn occurrences(ln: &Line, query: &str) -> Vec<(usize, usize)> {
    let q = query.to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    // Lowercased text, with the cell each byte came from.
    let mut text = String::new();
    let mut owner = Vec::new();
    for (k, c) in ln.cells.iter().enumerate() {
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

fn stamp(path: &std::path::Path) -> Option<(u64, SystemTime)> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.len(), m.modified().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raster::solid;

    fn pager(lines: usize, images: Vec<Placed>) -> Pager {
        let mut p = Pager::new(Box::new(|| Ok(String::new())), String::new(), gfx());
        p.doc = Frag {
            lines: vec![Line::default(); lines],
            images,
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
            }],
        );
        p.top = 3;
        let mut b = Vec::new();
        p.draw(&mut b);
        let s = String::from_utf8_lossy(&b);
        assert!(
            s.contains("\x1b[1;1H\x1b_Ga=p,q=2,C=1,i=7,p=1,x=0,y=90,w=40,h=225,c=2,r=5"),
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
    fn source_toggle_keeps_place() {
        let mut p = pager(0, vec![]);
        p.src = (0..40).map(|i| format!("Paragraph {i}.\n\n")).collect();
        let mut b = Vec::new();
        p.relayout(&mut b);
        p.top = 20; // block 10 on the page
        p.key("s", &mut b);
        assert!(p.source);
        assert_eq!(p.doc.lines[p.top].plain(), "Paragraph 10.");
        p.key("s", &mut b);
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
        assert_eq!(seen, [(0, 0), (0, 4), (2, 2), (0, 0)]);
        assert_eq!(p.search_status(), "\"a\" 1/3");
        p.search(-1);
        assert_eq!(p.matched, Some((2, 2)));
        p.search(-1);
        assert_eq!(p.matched, Some((0, 4)));
    }

    #[test]
    fn vim_keys() {
        let mut p = pager(100, vec![]);
        let mut b = Vec::new();
        for (keys, top) in [
            (&["j", "j"][..], 2),
            (&["5", "j"], 7),
            (&["k"], 6),
            (&["g", "g"], 0),
            (&["G"], 95),
            (&["g", "x", "g"], 95),
            (&["ctrl-u"], 93),
            (&["1", "0", "k"], 83),
        ] {
            for k in keys {
                assert!(!p.key(k, &mut b));
            }
            assert_eq!(p.top, top, "{keys:?}");
        }
        assert!(!p.key("?", &mut b) && p.help);
        assert!(!p.key("q", &mut b) && !p.help, "q closes the help first");
        assert!(!p.key("Z", &mut b) && p.key("Z", &mut b));
    }
}
