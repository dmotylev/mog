//! mog pages Markdown in a terminal with kitty graphics: large headings,
//! Mermaid diagrams and images are pictures, the rest is text.

mod bandtext;
mod changes;
mod config;
mod cursor;
mod highlight;
mod images;
mod ipc;
mod jobs;
mod keys;
mod layout;
mod mermaid;
mod notes;
mod pager;
mod raster;
mod remote;
mod resume;
mod signed;
mod styles;
mod term;

use std::ffi::OsString;
use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::{Mutex, mpsc};

use clap::{Parser, ValueEnum};

use crate::jobs::Jobs;
use crate::layout::{Layouter, dump};
use crate::pager::{Gfx, Msg, Pager, loader};
use crate::raster::Heads;
use crate::term::Tty;

#[derive(Parser)]
#[command(
    version,
    about = "A mongrel Markdown pager: picture headings, Mermaid diagrams and images, via Kitty graphics.\nBeside an AI agent in Rex, it shows you the agent's documents and sends your annotations back."
)]
struct Cli {
    /// Markdown file to show; - or no file reads standard input
    file: Option<PathBuf>,

    /// Mermaid theme: term (from the terminal's colours), auto (dark or
    /// default by background), or a Mermaid theme such as forest or neutral
    #[arg(short, long, value_name = "NAME")]
    theme: Option<String>,

    /// Heading font: a TTF, OTF or TTC file [default: Go Bold]
    #[arg(long, value_name = "FILE")]
    font: Option<PathBuf>,

    /// Show text only
    #[arg(long)]
    no_images: bool,

    /// Open in a new Rex pane, placed right, left, above or below, or in a
    /// new tab; it closes when mog quits
    #[arg(long, value_name = "WHERE", num_args = 0..=1, require_equals = true, default_missing_value = "right")]
    pane: Option<Pane>,

    /// With --pane, the Rex session to open in, for an agent that does not
    /// know its own pane ($REX_BLOCK unset or closed) when several sessions
    /// are open; $REX_SESSION works too
    #[arg(long, value_name = "NAME")]
    session: Option<String>,

    /// With --pane, the new pane's share of the split, in percent: its
    /// width beside, its height above or below [default: 50]
    #[arg(long, value_name = "PCT", value_parser = clap::value_parser!(u8).range(10..=90))]
    size: Option<u8>,

    /// With --pane, the new pane's width in columns, for a pane right or
    /// left; wins over --size
    #[arg(long, value_name = "COLS", value_parser = clap::value_parser!(u16).range(10..))]
    width: Option<u16>,

    /// With --pane, the new pane's height in rows, for a pane above or
    /// below; wins over --size
    #[arg(long, value_name = "ROWS", value_parser = clap::value_parser!(u16).range(3..))]
    height: Option<u16>,

    /// With --pane, open a new pane even if a mog pane in this tab could
    /// show the file
    #[arg(long)]
    new: bool,

    /// Close FILE in the mog pane of this Rex tab, leaving its other files
    #[arg(long)]
    close: bool,

    /// List the files open in the mog panes of this Rex tab, one a line:
    /// its path, then whether it is shown, its unsent annotations, whether it
    /// needs review and whether it changed since the user read it
    #[arg(long)]
    list: bool,

    /// Restart every running mog in place, with the files, views and
    /// annotations it has, as the mog now installed: after an upgrade
    #[arg(long)]
    restart: bool,

    /// With --list, print the files as JSON: path, shown, annotations, review
    /// and changed for each
    #[arg(long, requires = "list")]
    json: bool,

    /// Show FILE and ask the user to review it: it is marked until they
    /// paste its comments, or say they have none, into the agent's pane
    #[arg(long)]
    review: bool,

    /// Config file [default: ~/.config/mog/config.toml]
    #[arg(short, long, value_name = "FILE")]
    config: Option<PathBuf>,

    /// Print a config file with every setting, key and style at its
    /// default, commented out, and exit
    #[arg(long)]
    print_config: bool,

    /// Print the text layout at COLS columns and exit
    #[arg(long, value_name = "COLS")]
    dump: Option<usize>,

    /// Print the agent skill that explains how to use mog, and exit
    #[arg(long)]
    skill: bool,

    /// Delete FILE when mog quits; used for piped input shown in a pane
    #[arg(long, hide = true)]
    delete_file: bool,

    /// Take files from other mogs; used for panes opened with --pane
    #[arg(long, hide = true)]
    listen: bool,

    /// Bring back mog ID as Rex closed it, with its files, views and
    /// comments; Rex runs this after a restart when a trust rule allows it
    #[arg(long, value_name = "ID")]
    resume: Option<String>,

    /// With --resume: only say whether this mog can take over that state,
    /// and exit; a mog asks the new one before restarting as it
    #[arg(long, hide = true, requires = "resume")]
    check: bool,

    /// Size this pane once Rex has laid it out: WHERE,CELLS|PCT%,ANCHOR
    #[arg(long, hide = true)]
    fit: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Pane {
    Right,
    Left,
    Above,
    Below,
    Tab,
    /// Stay in this terminal.
    Off,
}

fn main() -> ExitCode {
    // Before any thread starts, and so no program mog runs gets it.
    let token = resume::take_token();
    let cli = Cli::parse();
    // Also before any thread starts: it may set REX_BLOCK.
    if cli.pane.is_some_and(|p| p != Pane::Off) || cli.list || cli.close {
        for (key, value) in own_pane() {
            // SAFETY: no other thread runs yet.
            unsafe {
                match value {
                    Some(v) => std::env::set_var(key, v),
                    None => std::env::remove_var(key),
                }
            }
        }
    }
    let resuming = cli.resume.clone().filter(|_| !cli.check);
    match run(cli, token) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("mog: {e}");
            // Rex closes the pane as soon as mog exits: so that the reason
            // can be read, and the annotations are not lost unseen, say
            // where the state is and wait.
            if let Some(id) = resuming
                && std::io::stdin().is_terminal()
            {
                if let Some(f) = resume::file_of(&id).filter(|f| f.exists()) {
                    eprintln!(
                        "mog: its files and unsent annotations are kept in {}",
                        f.display()
                    );
                }
                eprintln!("Press Enter to close.");
                let _ = std::io::stdin().read_line(&mut String::new());
            }
            ExitCode::FAILURE
        }
    }
}

/// The options saved with a state, without those this mog does not know,
/// such as one a newer or older mog had: those are dropped, with what
/// follows them up to the next option, their value. Gives the options kept
/// and those dropped.
fn known_args(args: &[String]) -> (Vec<String>, Vec<String>) {
    use clap::CommandFactory;
    let cmd = Cli::command();
    let known = |a: &str| {
        let name = a.split('=').next().unwrap_or(a);
        if let Some(long) = name.strip_prefix("--") {
            cmd.get_arguments().any(|x| x.get_long() == Some(long))
        } else if let Some(short) = name.strip_prefix('-') {
            let mut cs = short.chars();
            cs.next()
                .is_some_and(|c| cmd.get_arguments().any(|x| x.get_short() == Some(c)))
        } else {
            true
        }
    };
    let (mut kept, mut dropped) = (Vec::new(), Vec::new());
    let mut skipping = false;
    for a in args {
        if a.starts_with('-') {
            skipping = !known(a);
        }
        if skipping {
            dropped.push(a.clone());
        } else {
            kept.push(a.clone());
        }
    }
    (kept, dropped)
}

/// The agent skill, also published from skills/mog for `gh skill install`.
const SKILL: &str = include_str!("../skills/mog/SKILL.md");

fn run(mut cli: Cli, token: Option<String>) -> Result<(), String> {
    // What to run to restart: worked out now, while this program's file is
    // still the one running.
    let program = resume::program();
    let rex_token = token.clone();
    // Resuming: the options and files the mog had when Rex closed it.
    let mut resumed = None;
    let mut claimed = None;
    let mut dropped = Vec::new();
    if let Some(id) = cli.resume.clone() {
        let check = cli.check;
        // One mog per ID: a second one would fight the first over its state.
        // Only checking, it starts nothing, and the one asking holds it.
        if !check {
            claimed = resume::claim(&id)?;
        }
        let mut st = resume::load(&id)?;
        let cur = st.files.get(st.cur).map(|f| f.path.clone());
        st.files.retain(|f| f.path.exists());
        st.cur = cur
            .and_then(|c| st.files.iter().position(|f| f.path == c))
            .unwrap_or(0);
        let Some(file) = st.files.get(st.cur).map(|f| f.path.clone()) else {
            return Err(format!("--resume {id}: its files are gone"));
        };
        let args;
        (args, dropped) = known_args(&st.args);
        cli = Cli::try_parse_from(std::iter::once("mog".to_string()).chain(args))
            .map_err(|e| format!("--resume {id}: {e}"))?;
        if check {
            println!("ok");
            return Ok(());
        }
        // Restarted outside Rex's protocol: no record to keep it for.
        if token.is_none() {
            resume::discard(&id);
        }
        cli.resume = Some(id);
        cli.file = Some(file);
        resumed = Some(st);
    }
    if cli.skill {
        print!("{SKILL}");
        return Ok(());
    }
    if cli.print_config {
        print!("{}", config::sample());
        return Ok(());
    }
    if cli.list {
        return list_files(cli.json);
    }
    if cli.restart {
        return restart_all();
    }
    if cli.close {
        return close_file(&cli);
    }
    let cfg = config::load(cli.config.as_deref())?;
    let styles = cfg.paints()?;
    cli.size = cli.size.or(cfg.size);
    cli.width = cli.width.or(cfg.width);
    cli.height = cli.height.or(cfg.height);
    let theme = cli
        .theme
        .clone()
        .or(cfg.theme)
        .unwrap_or_else(|| "term".into());
    mermaid::valid_theme(&theme)?;
    let font = cli.font.clone().or(cfg.font);
    let images = !cli.no_images && cfg.images.unwrap_or(true);

    let stdin = match &cli.file {
        Some(p) => p.as_os_str() == "-",
        None if !std::io::stdin().is_terminal() => true,
        None => return Err("no file given; try mog --help".into()),
    };

    // An explicit --pane must work; one from the config only applies in Rex.
    let pane = cli.pane.or(cfg.pane).filter(|&p| p != Pane::Off);
    if let Some(pane) = pane {
        if std::env::var_os("REX_BLOCK").is_some() && cli.dump.is_none() {
            let reuse = !cli.new && cfg.reuse.unwrap_or(true);
            return open_pane(&cli, stdin, pane, reuse, &theme, font.as_deref(), images);
        }
        if cli.pane.is_some() {
            return Err(
                "--pane only works inside Rex; run `mog FILE` in a terminal instead, \
                 or `mog --dump COLS FILE` for plain text"
                    .into(),
            );
        }
    }

    type Load = Box<dyn Fn() -> Result<String, String>>;
    let (load, dir, name, key): (Load, PathBuf, String, Option<PathBuf>) = if stdin {
        let mut data = String::new();
        std::io::stdin()
            .read_to_string(&mut data)
            .map_err(|e| format!("stdin: {e}"))?;
        let load: Load = Box::new(move || Ok(data.clone()));
        (load, PathBuf::from("."), "stdin".into(), None)
    } else {
        let path = cli.file.clone().expect("checked above");
        let (load, dir) = loader(&path, cli.delete_file)?;
        let name = if cli.delete_file {
            "stdin".into()
        } else {
            path.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        let key = (!cli.delete_file).then(|| std::fs::canonicalize(&path).unwrap_or(path));
        (load, dir, name, key)
    };
    let src = load()?;

    if let Some(cols) = cli.dump {
        print!(
            "{}",
            dump(
                &Layouter {
                    src: &src,
                    hooks: None,
                    centre: cfg.centre.unwrap_or(true),
                }
                .layout(cols.max(1))
            )
        );
        return Ok(());
    }

    let font_data = match &font {
        Some(p) => Some(std::fs::read(p).map_err(|e| format!("font {}: {e}", p.display()))?),
        None => None,
    };
    let heads = Heads::new(font_data).map_err(|e| format!("font: {e}"))?;

    // Worker panics become error notes; printing them would garble the screen.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if std::thread::current().name() != Some(jobs::WORKER) {
            default_hook(info);
        }
    }));

    let (tx, rx) = mpsc::channel();
    let notify = Mutex::new(tx.clone());
    let jobs = Jobs::new(2, move || {
        let _ = notify
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .send(Msg::Jobs);
    });
    let tty = Tty::open().map_err(|e| {
        format!("{e}; mog needs a terminal (inside Rex, use --pane; or --dump COLS for plain text)")
    })?;
    let mut gfx = Gfx::new(heads, jobs, dir, theme, images);
    gfx.centre = cfg.centre.unwrap_or(true);
    gfx.remote = cfg.remote_images.unwrap_or(true);
    let restart_on_upgrade = cfg.restart_on_upgrade.unwrap_or(false);
    let zoom = cfg.viewer_zoom.unwrap_or(1.0);
    if !(0.1..=8.0).contains(&zoom) {
        return Err(format!(
            "viewer-zoom = {zoom}: use 0.1 to 8; 1 is natural size"
        ));
    }
    let mut pager = Pager::new(name, key, load, src, gfx);
    (pager.view_start, pager.view_level) = (zoom, zoom);
    pager.from = std::env::var("MOG_FROM").ok();
    if cli.review {
        pager.ask_review();
    }
    // Rex can bring back a mog in a pane after it restarts, if it shows a
    // file it can read again.
    if let Some(token) = token.filter(|_| !stdin && !cli.delete_file) {
        pager.resume = Some(resume::Resume::new(
            token,
            cli.resume.clone(),
            claimed.take(),
        ));
    }
    if let Some(st) = &resumed {
        pager.resume_from(st);
    }
    if !dropped.is_empty() {
        pager.say(format!(
            "resumed without options this mog does not know: {}",
            dropped.join(" ")
        ));
    }
    pager.program = program.clone();
    // Resumed without Rex's token: still hold the ID while running.
    let _claimed = claimed;
    if let (Some(spec), Ok(me)) = (cli.fit.clone(), std::env::var("REX_BLOCK")) {
        std::thread::spawn(move || fit_pane(&spec, &me));
    }
    pager.keys = keys::Keys::new(&cfg.keys)?;
    pager.styles = styles;
    pager.marks = cfg.marks.resolve()?;
    if let Some(p) = cli.file.as_ref().filter(|_| !stdin && !cli.delete_file) {
        pager.watch(p.clone());
    }
    // Kept until mog quits, so other mogs can hand over files meanwhile.
    let _listening = std::env::var("REX_BLOCK")
        .ok()
        .filter(|_| cli.listen)
        .and_then(|block| ipc::listen(&block, tx.clone()).ok());
    if _listening.is_some() {
        pager.take_files(pass_on(&cli));
    }
    let _control = ipc::control(tx.clone()).ok();
    if let Some(f) = resume::program_file(&program) {
        pager.watch_program(f, restart_on_upgrade);
    }
    // For resuming, by Rex or after a restart.
    pager.args = resume_args(&cli);
    pager.run(tty, tx, rx)?;
    let Some(id) = pager.restarting.take() else {
        return Ok(());
    };
    // Gone before the new mog makes them again.
    drop((_listening, _control, _claimed, pager));
    let mut cmd = std::process::Command::new(&program);
    cmd.args(["--resume", &id]);
    if let Some(t) = rex_token {
        cmd.env("OSC7577_TOKEN", t);
    }
    use std::os::unix::process::CommandExt;
    Err(format!("restarting as {program}: {}", cmd.exec()))
}

/// `mog --restart`: asks every running mog to start again.
fn restart_all() -> Result<(), String> {
    let answers = ipc::restart_all();
    if answers.is_empty() {
        return Err("no mog is running".into());
    }
    let ok = answers.iter().filter(|(_, a)| a == "ok").count();
    println!("{ok} of {} mogs restarting", answers.len());
    for (pid, a) in answers.iter().filter(|(_, a)| a != "ok") {
        println!("mog {pid}: {a}");
    }
    Ok(())
}

/// Runs this mog again in a new Rex pane, with the same settings spelled out,
/// prints the pane's block ID and returns at once. Rex closes the pane when
/// the command exits. Piped input goes through a private temporary file,
/// which the new mog deletes once it has read it.
fn open_pane(
    cli: &Cli,
    stdin: bool,
    pane: Pane,
    reuse: bool,
    theme: &str,
    font: Option<&Path>,
    images: bool,
) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    let (file, name, temp) = if stdin {
        let mut data = Vec::new();
        std::io::stdin()
            .read_to_end(&mut data)
            .map_err(|e| format!("stdin: {e}"))?;
        let mut f = tempfile::Builder::new()
            .prefix("mog-")
            .suffix(".md")
            .tempfile()
            .map_err(|e| e.to_string())?;
        f.write_all(&data).map_err(|e| e.to_string())?;
        let (_, path) = f.keep().map_err(|e| e.to_string())?;
        (path, "stdin".to_string(), true)
    } else {
        let file = cli.file.clone().expect("checked by the caller");
        // Errors in the new pane would vanish with it, so check here first.
        std::fs::File::open(&file).map_err(|e| format!("{}: {e}", file.display()))?;
        if let Some(f) = font {
            Heads::new(Some(
                std::fs::read(f).map_err(|e| format!("font {}: {e}", f.display()))?,
            ))
            .map_err(|e| format!("font: {e}"))?;
        }
        let name = file
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        (cwd.join(file), name, false)
    };
    if reuse {
        let req = ipc::Open {
            path: file.clone(),
            name: name.clone(),
            delete: temp,
            close: false,
            from: std::env::var("REX_BLOCK").ok(),
            review: cli.review,
            list: false,
        };
        if let Some(block) = reuse_pane(&req, session(cli).as_deref()) {
            let _ = rex(&["block".into(), "focus".into(), block.clone().into()]);
            eprintln!("mog: showing {name} in the mog pane already open in this tab");
            println!("{block}");
            return Ok(());
        }
    }
    let result = spawn_pane(
        cli, &exe, &cwd, &file, &name, temp, pane, theme, font, images,
    );
    if result.is_err() && temp {
        let _ = std::fs::remove_file(&file);
    }
    let block = result?;
    println!("{block}");
    Ok(())
}

/// The options a resumed mog starts with: those it was given, without
/// its file or anything about opening a pane.
fn resume_args(cli: &Cli) -> Vec<String> {
    let mut args = vec!["--pane=off".to_string()];
    if let Some(t) = &cli.theme {
        args.push(format!("--theme={t}"));
    }
    if let Some(f) = &cli.font {
        args.push(format!("--font={}", f.display()));
    }
    if cli.no_images {
        args.push("--no-images".into());
    }
    if let Some(c) = &cli.config {
        args.push(format!("--config={}", c.display()));
    }
    if cli.listen {
        args.push("--listen".into());
    }
    args
}

/// The settings a mog in a pane was given, to pass on to a mog it opens.
fn pass_on(cli: &Cli) -> Vec<OsString> {
    let mut args: Vec<OsString> = Vec::new();
    if let Some(t) = &cli.theme {
        args.push(format!("--theme={t}").into());
    }
    if let Some(pct) = cli.size {
        args.push(format!("--size={pct}").into());
    }
    if let Some(n) = cli.width {
        args.push(format!("--width={n}").into());
    }
    if let Some(n) = cli.height {
        args.push(format!("--height={n}").into());
    }
    if let Some(f) = &cli.font {
        args.extend(["--font".into(), f.clone().into_os_string()]);
    }
    if cli.no_images {
        args.push("--no-images".into());
    }
    if let Some(c) = &cli.config {
        args.extend(["--config".into(), c.clone().into_os_string()]);
    }
    args
}

/// Where an agent's REX_BLOCK and REX_SESSION are stale, as when its
/// commands run under a process started in a pane long closed (Codex can
/// do this), the pane it runs in, found as the one whose program works in
/// this directory. Gives the variables to change: REX_BLOCK set to that
/// pane, a stale REX_SESSION removed. Nothing when REX_BLOCK is a live
/// pane, or outside Rex.
fn own_pane() -> Vec<(&'static str, Option<String>)> {
    let in_rex = ["REX_BLOCK", "REX_SESSION", "REX_SERVER"]
        .iter()
        .any(|k| std::env::var_os(k).is_some());
    if !in_rex {
        return Vec::new();
    }
    let json = |args: &[&str]| -> Option<serde_json::Value> {
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        let out = rex(&args).ok().filter(|o| o.status.success())?;
        serde_json::from_slice(&out.stdout).ok()
    };
    // Rex lists panes one session at a time.
    let Some(sessions) = json(&["session", "ls", "--json"]) else {
        return Vec::new();
    };
    let sessions = sessions["sessions"].as_array().cloned().unwrap_or_default();
    let blocks: Vec<String> = sessions
        .iter()
        .filter_map(|x| x["session_id"].as_str())
        .filter_map(|id| json(&["block", "ls", "--json", "-s", id]))
        .flat_map(|v| v["blocks"].as_array().cloned().unwrap_or_default())
        .filter_map(|b| b["block_id"].as_str().map(str::to_owned))
        .collect();
    let me = std::env::var("REX_BLOCK").ok();
    if blocks.is_empty() || me.as_ref().is_some_and(|m| blocks.contains(m)) {
        return Vec::new();
    }
    let mut changes = Vec::new();
    if let Ok(s) = std::env::var("REX_SESSION") {
        let live = sessions.iter().any(|x| {
            x["session_id"].as_str() == Some(s.as_str()) || x["label"].as_str() == Some(s.as_str())
        });
        if !live {
            changes.push(("REX_SESSION", None));
        }
    }
    let Ok(here) = std::env::current_dir() else {
        return changes;
    };
    let here = here.canonicalize().unwrap_or(here);
    let (here, json) = (&here, &json);
    // Each pane's foreground program and where it works, asked in parallel.
    let found: Vec<(String, String)> = std::thread::scope(|sc| {
        let asks: Vec<_> = blocks
            .iter()
            .map(|id| {
                sc.spawn(move || {
                    let v = json(&["block", "call", "-b", id, "process"])?;
                    let fg = &v["foreground"];
                    let cwd = PathBuf::from(fg["cwd"].as_str()?);
                    let cwd = cwd.canonicalize().unwrap_or(cwd);
                    let name = fg["name"].as_str()?.to_owned();
                    (&cwd == here && name != "mog").then(|| (id.clone(), name))
                })
            })
            .collect();
        asks.into_iter()
            .filter_map(|h| h.join().ok().flatten())
            .collect()
    });
    if let Some(id) = own_pick(&found) {
        changes.push(("REX_BLOCK", Some(id)));
    }
    changes
}

/// Of the panes working in this directory, by ID and foreground program,
/// the one an agent runs in: only when it is the only one. With two, mog
/// cannot tell, and a wrong guess would open the file, and later paste the
/// annotations, in the wrong place.
fn own_pick(found: &[(String, String)]) -> Option<String> {
    match found {
        [only] => Some(only.0.clone()),
        _ => None,
    }
}

/// The Rex session asked for, by --session or REX_SESSION.
fn session(cli: &Cli) -> Option<String> {
    cli.session
        .clone()
        .or_else(|| std::env::var("REX_SESSION").ok())
        .filter(|s| !s.is_empty())
}

/// Mog panes in the current Rex tab, the newest first, that take files.
/// REX_BLOCK names the tab, unless it is stale, as in an agent session
/// that outlived its pane; then the active tab of `session`, or of the
/// only session, is used.
fn tab_panes(session: Option<&str>) -> Vec<String> {
    let json = |args: &[&str]| -> Option<serde_json::Value> {
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        let out = rex(&args).ok().filter(|o| o.status.success())?;
        serde_json::from_slice(&out.stdout).ok()
    };
    // With several sessions, Rex lists one: the pane's, or the one asked for.
    let mut ls = vec!["block", "ls", "--json"];
    if let Some(s) = session.filter(|_| std::env::var_os("REX_BLOCK").is_none()) {
        ls.extend(["-s", s]);
    }
    let Some(listed) = json(&ls) else {
        return Vec::new();
    };
    let blocks = listed["blocks"].as_array().cloned().unwrap_or_default();
    let me = std::env::var("REX_BLOCK").ok();
    let window = match blocks
        .iter()
        .find(|b| b["block_id"].as_str() == me.as_deref())
    {
        Some(b) => b["window_id"].as_str().map(str::to_owned),
        None => {
            let mut args = vec!["session", "inspect", "--json"];
            if let Some(s) = session {
                args.extend(["-s", s]);
            }
            json(&args).and_then(|s| s["active_window_id"].as_str().map(str::to_owned))
        }
    };
    let Some(window) = window else {
        return Vec::new();
    };
    let mut ids: Vec<String> = blocks
        .iter()
        .filter(|b| b["window_id"].as_str() == Some(&window))
        .filter_map(|b| b["block_id"].as_str())
        .filter(|id| Some(*id) != me.as_deref() && ipc::socket(id).exists())
        .map(str::to_owned)
        .collect();
    // Block IDs are time-ordered UUIDs, so the newest pane sorts last.
    ids.sort_unstable_by(|a, b| b.cmp(a));
    ids
}

/// Hands `req` to a mog pane in the current Rex tab and returns its ID.
fn reuse_pane(req: &ipc::Open, session: Option<&str>) -> Option<String> {
    tab_panes(session).into_iter().find(|id| ipc::send(id, req))
}

/// `mog --list`: the files open in the mog panes of this tab.
fn list_files(json: bool) -> Result<(), String> {
    if std::env::var_os("REX_BLOCK").is_none() {
        return Err("--list only works inside Rex".into());
    }
    let files: Vec<ipc::Listed> = tab_panes(None)
        .iter()
        .filter_map(|id| ipc::list(id))
        .flatten()
        .collect();
    if files.is_empty() {
        return Err("no mog pane is open in this Rex tab".into());
    }
    if json {
        println!(
            "{}",
            serde_json::to_string(&files).map_err(|e| e.to_string())?
        );
        return Ok(());
    }
    for f in files {
        println!("{}", listed(&f));
    }
    Ok(())
}

/// A line of `mog --list`: the path, then what there is to know, after a
/// tab.
fn listed(f: &ipc::Listed) -> String {
    let mut what = Vec::new();
    if f.shown {
        what.push("shown".to_string());
    }
    match f.annotations {
        0 => {}
        1 => what.push("1 unsent annotation".into()),
        n => what.push(format!("{n} unsent annotations")),
    }
    if f.review {
        what.push("needs review".into());
    }
    if f.changed {
        what.push("changed since read".into());
    }
    if what.is_empty() {
        f.path.clone()
    } else {
        format!("{}\t{}", f.path, what.join(", "))
    }
}

/// `mog --close FILE`: closes FILE in whichever mog pane of the tab has it.
fn close_file(cli: &Cli) -> Result<(), String> {
    let file = cli
        .file
        .as_ref()
        .filter(|f| f.as_os_str() != "-")
        .ok_or("--close needs the FILE to close")?;
    if std::env::var_os("REX_BLOCK").is_none() {
        return Err("--close only works inside Rex".into());
    }
    let path = std::env::current_dir()
        .map_err(|e| e.to_string())?
        .join(file);
    let req = ipc::Open {
        path,
        name: String::new(),
        delete: false,
        close: true,
        from: None,
        review: false,
        list: false,
    };
    let closed = tab_panes(None)
        .into_iter()
        .filter(|id| ipc::send(id, &req))
        .count();
    if closed == 0 {
        return Err(format!(
            "{} is not open in a mog pane in this Rex tab",
            file.display()
        ));
    }
    println!("closed {}", file.display());
    Ok(())
}

/// The new pane's share of the split: from its width or height in cells
/// and the size of the pane it splits, else the size setting.
fn ratio(cli: &Cli, pane: Pane) -> Option<u8> {
    let want = match pane {
        Pane::Right | Pane::Left => cli.width.map(|n| (n, "columns")),
        Pane::Above | Pane::Below => cli.height.map(|n| (n, "rows")),
        _ => None,
    };
    let cells = want.and_then(|(n, dim)| {
        let block = std::env::var("REX_BLOCK").ok()?;
        let out = rex(&[
            "block".into(),
            "call".into(),
            "-b".into(),
            block.into(),
            "size".into(),
        ])
        .ok()?;
        let size: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
        let total = size.get(dim)?.as_u64()?;
        // The split's divider takes a cell.
        let pct = (n as u64 * 100 + total / 2) / total.max(1);
        Some(pct.clamp(10, 90) as u8)
    });
    cells.or(cli.size)
}

fn rex(args: &[OsString]) -> Result<std::process::Output, String> {
    Command::new("rex")
        .args(args)
        .output()
        .map_err(|e| format!("rex: {e}"))
}

fn stale_block(err: &str) -> bool {
    err.contains("block target") && err.contains("not found")
}

/// What to do when Rex cannot tell where to open the pane: mog runs
/// outside any pane it can name, as an agent in the background may, and
/// several sessions are open.
fn which_session() -> String {
    let names: Vec<String> = rex(&["session".into(), "ls".into(), "--json".into()])
        .ok()
        .and_then(|o| serde_json::from_slice::<serde_json::Value>(&o.stdout).ok())
        .and_then(|v| {
            v["sessions"].as_array().map(|a| {
                a.iter()
                    .filter_map(|s| s["label"].as_str().map(str::to_owned))
                    .collect()
            })
        })
        .unwrap_or_default();
    let mut msg = "this program's Rex pane is unknown ($REX_BLOCK is unset or names a \
                   closed pane) and several Rex sessions are open, so mog cannot tell \
                   where to open the pane. Rerun with --session NAME, the session the \
                   user works in with you"
        .to_string();
    if !names.is_empty() {
        msg.push_str(&format!("; open sessions: {}", names.join(", ")));
    }
    msg
}

/// rex's first error line, with advice when a sandbox keeps it from the
/// Rex server.
fn rex_error(err: &str) -> String {
    let first = err.lines().next().unwrap_or("failed");
    let lower = err.to_lowercase();
    if lower.contains("operation not permitted") || lower.contains("permission denied") {
        return format!(
            "cannot reach the Rex server; a sandbox is probably blocking it. \
             Rerun mog outside the sandbox (with escalated permissions). rex said: {first}"
        );
    }
    format!("rex: {first}")
}

#[allow(clippy::too_many_arguments)]
fn spawn_pane(
    cli: &Cli,
    exe: &Path,
    cwd: &Path,
    file: &Path,
    name: &str,
    temp: bool,
    pane: Pane,
    theme: &str,
    font: Option<&Path>,
    images: bool,
) -> Result<String, String> {
    let mut args: Vec<OsString> = vec!["run".into()];
    if pane != Pane::Tab {
        let dir = pane
            .to_possible_value()
            .expect("not skipped")
            .get_name()
            .to_string();
        args.extend(["--split".into(), dir.into()]);
        if let Some(pct) = ratio(cli, pane) {
            args.extend(["--ratio".into(), pct.to_string().into()]);
        }
        if let Some(block) = std::env::var_os("REX_BLOCK") {
            args.extend(["--block".into(), block]);
        }
    }
    let session = session(cli);
    if std::env::var_os("REX_BLOCK").is_none()
        && let Some(s) = &session
    {
        args.extend(["--session".into(), s.into()]);
    }
    if std::env::var_os("MOG_LOG").is_some() {
        args.extend(["--env".into(), "MOG_LOG".into()]);
    }
    // The pane that asked, so comments on the file can go back to it.
    if let Ok(from) = std::env::var("REX_BLOCK") {
        args.extend(["--env".into(), format!("MOG_FROM={from}").into()]);
    }
    args.extend([
        "--json".into(),
        "--shell=none".into(),
        "--cwd".into(),
        cwd.as_os_str().into(),
    ]);
    args.extend([
        "--label".into(),
        format!("mog {name}").into(),
        "--".into(),
        exe.as_os_str().into(),
    ]);
    args.extend(["--pane=off".into(), format!("--theme={theme}").into()]);
    // A pane asked for with --new keeps to its file.
    if !cli.new {
        args.push("--listen".into());
    }
    if let Some(f) = font {
        args.extend(["--font".into(), cwd.join(f).into_os_string()]);
    }
    if !images {
        args.push("--no-images".into());
    }
    if let Some(c) = &cli.config {
        args.extend(["--config".into(), cwd.join(c).into_os_string()]);
    }
    if temp {
        args.push("--delete-file".into());
    }
    if cli.review {
        args.push("--review".into());
    }
    // The new mog sizes its pane once Rex has laid it out, so this returns
    // at once.
    if let (Some(want), Ok(anchor)) = (fit_spec(cli, pane), std::env::var("REX_BLOCK")) {
        args.push(format!("--fit={want},{anchor}").into());
    }
    args.extend(["--".into(), file.as_os_str().into()]);

    let mut out = rex(&args)?;
    // REX_BLOCK can name a pane that is gone, for example in an agent session
    // started in a pane that was later closed. Split beside the focused pane.
    if !out.status.success()
        && stale_block(&String::from_utf8_lossy(&out.stderr))
        && let Some(i) = args.iter().position(|a| a == "--block")
    {
        args.drain(i..i + 2);
        if let Some(s) = &session {
            args.splice(i..i, ["--session".into(), s.into()]);
        }
        out = rex(&args)?;
    }
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        if err.contains("ambiguous") && session.is_none() {
            return Err(which_session());
        }
        return Err(rex_error(&err));
    }
    let created: serde_json::Value =
        serde_json::from_slice(&out.stdout).map_err(|e| format!("rex: {e}"))?;
    let block: String = created["block_ids"][0]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| "rex: no block ID in its reply".to_string())?;
    Ok(block)
}

/// What `--fit` asks for: where the pane is, and its size in cells or
/// as a percentage.
fn fit_spec(cli: &Cli, pane: Pane) -> Option<String> {
    let cells = match pane {
        Pane::Right | Pane::Left => cli.width,
        Pane::Above | Pane::Below => cli.height,
        Pane::Tab | Pane::Off => return None,
    };
    let dir = pane.to_possible_value()?.get_name().to_string();
    match (cells, cli.size) {
        (Some(n), _) => Some(format!("{dir},{n}")),
        (None, Some(p)) => Some(format!("{dir},{p}%")),
        _ => None,
    }
}

/// A pane's size in cells as Rex client `client` lays it out, or as the
/// client that laid it out last does, and which client that is. The
/// block's owner can be a client that has not shown it at all.
fn pane_size(block: &str, client: Option<&str>) -> Option<(u64, u64, String)> {
    let out = rex(&[
        "block".into(),
        "call".into(),
        "-b".into(),
        block.into(),
        "size".into(),
    ])
    .ok()?;
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    let all = v["desired"].as_array()?;
    let d = match client {
        Some(c) => all.iter().find(|d| d["client_id"].as_str() == Some(c))?,
        None => all
            .iter()
            .max_by_key(|d| d["updated_at"].as_str().unwrap_or("").to_string())?,
    };
    Some((
        d["columns"].as_u64()?,
        d["rows"].as_u64()?,
        d["client_id"].as_str()?.to_string(),
    ))
}

/// Moves the border between this pane and the one it split from, so this
/// one is as wide or tall as `spec` asks. Rex's own ratio is only a share
/// of the split, and it can balance the panes again as one opens, so this
/// waits for the layout to settle first.
fn fit_pane(spec: &str, block: &str) {
    let mut parts = spec.splitn(3, ',');
    let (Some(dir), Some(want), Some(anchor)) = (parts.next(), parts.next(), parts.next()) else {
        return;
    };
    let across = matches!(dir, "right" | "left");
    let dim = |s: &(u64, u64, String)| if across { s.0 } else { s.1 };
    // Both as the client showing the new pane lays them out.
    let sizes = || {
        let mine = pane_size(block, None)?;
        let theirs = pane_size(anchor, Some(&mine.2))?;
        Some((dim(&theirs), dim(&mine)))
    };
    let settle = || {
        let mut last = None;
        for _ in 0..40 {
            std::thread::sleep(std::time::Duration::from_millis(150));
            let now = sizes();
            if now.is_some() && now == last {
                return now;
            }
            last = now;
        }
        None
    };
    let Some(session) = rex(&["whoami".into(), "--json".into()])
        .ok()
        .and_then(|o| serde_json::from_slice::<serde_json::Value>(&o.stdout).ok())
        .and_then(|v| v["session_id"].as_str().map(str::to_owned))
    else {
        return;
    };
    // Rex rounds the border to whole cells, so aim again by what is off.
    let mut aim: Option<f64> = None;
    for _ in 0..4 {
        let Some((a, b)) = settle() else { return };
        // The two panes and the divider between them.
        let total = a + b + 1;
        let want = match want.strip_suffix('%') {
            Some(p) => total * p.parse::<u64>().unwrap_or(50) / 100,
            None => want.parse().unwrap_or(b),
        }
        .clamp(3, total.saturating_sub(4));
        if b == want {
            return;
        }
        let target = match aim {
            Some(t) => t + want as f64 - b as f64,
            None => want as f64 + 0.5,
        };
        aim = Some(target);
        // The part before the border gets the ratio's share; the divider
        // goes with the part after.
        let (before, after, ratio) = match dir {
            "right" | "below" => (anchor, block, 1.0 - (target + 1.0) / total as f64),
            _ => (block, anchor, target / total as f64),
        };
        let call = serde_json::json!({
            "session_id": session,
            "direction": if across { "horizontal" } else { "vertical" },
            "before_block_id": before,
            "after_block_id": after,
            "ratio": ratio.clamp(0.01, 0.99),
        });
        let _ = rex(&[
            "api".into(),
            "call".into(),
            "session.resize_pane".into(),
            call.to_string().into(),
        ]);
    }
}

#[cfg(test)]
mod rex_tests {
    use super::*;

    #[test]
    fn this_version_is_in_the_changelog() {
        let log = include_str!("../CHANGELOG.md");
        let head = format!("## {} ", env!("CARGO_PKG_VERSION"));
        assert!(
            log.lines().any(|l| l.starts_with(&head)),
            "CHANGELOG.md has no section {head:?}: its release notes would be empty"
        );
    }

    #[test]
    fn resumed_options_this_mog_does_not_know_are_dropped() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let (kept, dropped) = known_args(&args(&[
            "--size",
            "55",
            "--gone",
            "x",
            "y",
            "--theme=term",
            "--gone-too=1",
            "-c",
            "f.toml",
        ]));
        assert_eq!(
            kept,
            args(&["--size", "55", "--theme=term", "-c", "f.toml"])
        );
        assert_eq!(dropped, args(&["--gone", "x", "y", "--gone-too=1"]));
        assert!(Cli::try_parse_from(std::iter::once("mog".to_string()).chain(kept)).is_ok());
    }

    #[test]
    fn list_lines() {
        let f = |comments, review, shown| ipc::Listed {
            path: "/p/plan.md".into(),
            shown,
            annotations: comments,
            review,
            changed: false,
        };
        assert_eq!(listed(&f(0, false, false)), "/p/plan.md");
        assert_eq!(
            listed(&f(2, true, true)),
            "/p/plan.md\tshown, 2 unsent annotations, needs review"
        );
        assert_eq!(
            listed(&f(1, false, false)),
            "/p/plan.md\t1 unsent annotation"
        );
    }

    #[test]
    fn rex_errors() {
        assert!(stale_block("Error: block target \"block:01\" not found"));
        let pane = |id: &str, name: &str| (id.to_string(), name.to_string());
        assert_eq!(own_pick(&[pane("a", "fish")]).as_deref(), Some("a"));
        assert_eq!(own_pick(&[pane("a", "fish"), pane("b", "codex")]), None);
        assert_eq!(own_pick(&[pane("a", "claude"), pane("b", "codex")]), None);
        assert_eq!(own_pick(&[]), None);
        assert!(!stale_block("Error: session not found"));
        let sandbox = "Error: REX_SERVER: connecting to Rex server unix://x: dial unix x: connect: operation not permitted";
        assert!(rex_error(sandbox).starts_with("cannot reach the Rex server; a sandbox"));
        assert_eq!(rex_error("Error: nope\nmore"), "rex: Error: nope");
    }
}
