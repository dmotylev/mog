//! mog pages Markdown in a terminal with kitty graphics: large headings,
//! Mermaid diagrams and local images are pictures, the rest is text.

mod config;
mod highlight;
mod images;
mod jobs;
mod layout;
mod mermaid;
mod pager;
mod raster;
mod term;

use std::ffi::OsString;
use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::{Mutex, mpsc};

use clap::{Parser, ValueEnum};

use crate::jobs::Jobs;
use crate::layout::{Layouter, dump};
use crate::pager::{Gfx, Msg, Pager};
use crate::raster::Heads;
use crate::term::Tty;

#[derive(Parser)]
#[command(
    version,
    about = "A mongrel Markdown pager: picture headings, Mermaid diagrams and images, via kitty graphics."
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

    /// Config file [default: ~/.config/mog/config.toml]
    #[arg(short, long, value_name = "FILE")]
    config: Option<PathBuf>,

    /// Print the text layout at COLS columns and exit
    #[arg(long, value_name = "COLS")]
    dump: Option<usize>,

    /// Print the agent skill that explains how to use mog, and exit
    #[arg(long)]
    skill: bool,

    /// Delete FILE when mog quits; used for piped input shown in a pane
    #[arg(long, hide = true)]
    delete_file: bool,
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
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("mog: {e}");
            ExitCode::FAILURE
        }
    }
}

/// The agent skill, also published from skills/mog for `gh skill install`.
const SKILL: &str = include_str!("../skills/mog/SKILL.md");

fn run(cli: Cli) -> Result<(), String> {
    if cli.skill {
        print!("{SKILL}");
        return Ok(());
    }
    let cfg = config::load(cli.config.as_deref())?;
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
            return open_pane(&cli, stdin, pane, &theme, font.as_deref(), images);
        }
        if cli.pane.is_some() {
            return Err(
                "--pane only works inside Rex; run `mog FILE` in a terminal instead, \
                 or `mog --dump COLS FILE` for plain text"
                    .into(),
            );
        }
    }

    let (load, dir): (Box<dyn Fn() -> Result<String, String>>, PathBuf) = if stdin {
        let mut data = String::new();
        std::io::stdin()
            .read_to_string(&mut data)
            .map_err(|e| format!("stdin: {e}"))?;
        (Box::new(move || Ok(data.clone())), PathBuf::from("."))
    } else {
        let path = cli.file.clone().expect("checked above");
        let dir = path
            .parent()
            .filter(|d| !d.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
            .to_path_buf();
        let show = path.display().to_string();
        (
            Box::new(move || std::fs::read_to_string(&path).map_err(|e| format!("{show}: {e}"))),
            dir,
        )
    };
    let src = load();
    if cli.delete_file
        && let Some(p) = &cli.file
    {
        let _ = std::fs::remove_file(p);
    }
    let src = src?;

    if let Some(cols) = cli.dump {
        print!(
            "{}",
            dump(
                &Layouter {
                    src: &src,
                    hooks: None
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
    let gfx = Gfx::new(heads, jobs, dir, theme, images);
    let mut pager = Pager::new(load, src, gfx);
    if let Some(p) = cli.file.as_ref().filter(|_| !stdin && !cli.delete_file) {
        pager.watch(p.clone());
    }
    pager.run(tty, tx, rx)
}

/// Runs this mog again in a new Rex pane, with the same settings spelled out,
/// prints the pane's block ID and returns at once. Rex closes the pane when
/// the command exits. Piped input goes through a private temporary file,
/// which the new mog deletes once it has read it.
fn open_pane(
    cli: &Cli,
    stdin: bool,
    pane: Pane,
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
    // A file already open in a mog pane gets that pane focused, not a twin.
    let record = (!temp).then(|| pane_record(&file));
    if let Some(block) = record.as_deref().and_then(open_block)
        && rex(&["block".into(), "focus".into(), block.clone().into()])
            .is_ok_and(|o| o.status.success())
    {
        eprintln!("mog: {name} is already open; focused its pane");
        println!("{block}");
        return Ok(());
    }
    let result = spawn_pane(
        cli, &exe, &cwd, &file, &name, temp, pane, theme, font, images,
    );
    if result.is_err() && temp {
        let _ = std::fs::remove_file(&file);
    }
    let block = result?;
    if let Some(r) = record {
        let _ = std::fs::write(r, &block);
    }
    println!("{block}");
    Ok(())
}

/// Where the block ID of the pane showing `file` is kept. A pane closes when
/// its mog exits, so an ID that rex can still focus is that file's pane.
fn pane_record(file: &Path) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let file = std::fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
    let mut h = std::collections::hash_map::DefaultHasher::new();
    file.hash(&mut h);
    std::env::temp_dir().join(format!("mog-pane-{:016x}", h.finish()))
}

fn open_block(record: &Path) -> Option<String> {
    let id = std::fs::read_to_string(record).ok()?;
    let id = id.trim();
    id.starts_with("block:").then(|| id.to_string())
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
        if let Some(block) = std::env::var_os("REX_BLOCK") {
            args.extend(["--block".into(), block]);
        }
    }
    if std::env::var_os("MOG_LOG").is_some() {
        args.extend(["--env".into(), "MOG_LOG".into()]);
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
    args.extend(["--".into(), file.as_os_str().into()]);

    let mut out = rex(&args)?;
    // REX_BLOCK can name a pane that is gone, for example in an agent session
    // started in a pane that was later closed. Split beside the focused pane.
    if !out.status.success()
        && stale_block(&String::from_utf8_lossy(&out.stderr))
        && let Some(i) = args.iter().position(|a| a == "--block")
    {
        args.drain(i..i + 2);
        out = rex(&args)?;
    }
    if !out.status.success() {
        return Err(rex_error(&String::from_utf8_lossy(&out.stderr)));
    }
    let created: serde_json::Value =
        serde_json::from_slice(&out.stdout).map_err(|e| format!("rex: {e}"))?;
    created["block_ids"][0]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| "rex: no block ID in its reply".into())
}

#[cfg(test)]
mod rex_tests {
    use super::*;

    #[test]
    fn rex_errors() {
        assert!(stale_block("Error: block target \"block:01\" not found"));
        assert!(!stale_block("Error: session not found"));
        let sandbox = "Error: REX_SERVER: connecting to Rex server unix://x: dial unix x: connect: operation not permitted";
        assert!(rex_error(sandbox).starts_with("cannot reach the Rex server; a sandbox"));
        assert_eq!(rex_error("Error: nope\nmore"), "rex: Error: nope");
    }

    #[test]
    fn pane_records() {
        let here = std::env::current_dir().unwrap();
        assert_eq!(
            pane_record(Path::new("sample.md")),
            pane_record(&here.join("src/../sample.md"))
        );
        assert_ne!(
            pane_record(Path::new("sample.md")),
            pane_record(Path::new("README.md"))
        );
        let dir = tempfile::tempdir().unwrap();
        let r = dir.path().join("r");
        assert_eq!(open_block(&r), None);
        std::fs::write(&r, "block:01\n").unwrap();
        assert_eq!(open_block(&r).as_deref(), Some("block:01"));
        std::fs::write(&r, "junk").unwrap();
        assert_eq!(open_block(&r), None);
    }
}
