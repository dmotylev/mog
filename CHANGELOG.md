# Changelog

What changed in each release, newest first. A release's section here is the
top of its notes on GitHub.

## 0.13.4 — 2026-12-15

### Added

- `Y` copies all annotations, of every file, to the clipboard, as they
  would be pasted, for when there is no agent's pane to paste them into.
  They stay, to send or copy again.
- `D` deletes this file's annotations and `ctrl-shift-d` those of every
  file. `u` brings back the annotations deleted last, including one left
  empty on its band, and `ctrl-r` deletes them again. On a band, `D` and `u`
  still edit the annotation's text, as in vim.

## 0.13.3 — 2026-12-15

### Fixed

- `mog --pane` works for an agent whose commands carry the Rex pane and
  session of a pane closed long ago, as Codex's can after `/rename`. mog
  opens beside the one pane whose program works in its folder. When it
  cannot tell, as with two agents in one folder, it does not guess: it says
  to rerun with `--session NAME` and lists the open sessions.

### Added

- `--session NAME` opens the pane in that Rex session; `REX_SESSION` works
  too.

## 0.13.2 — 2026-12-14

### Fixed

- Annotations pasted into an agent that renders Markdown, such as Codex, no
  longer show the line number and the annotation inside the quoted passage.
  Each now says where first, then quotes the passage, then gives the
  annotation after a blank line:

  ```text
  Line 5:
  > the quoted passage

  the annotation
  ```

## 0.13.1 — 2026-12-12

### Changed

- Hints show keys in bold among dim words, like a keycap legend: `Enter keep ·
  Shift-Enter new line · opt-/ all keys`. `key` under `[styles]` sets how
  keys look.
- While you write an annotation, the bottom line says how to keep it and how
  to start a line. In a narrow pane, an empty annotation's hint keeps how to
  finish, `Enter keep`, the longest.

## 0.13.0 — 2026-12-12

### Changed

- Writing an annotation, `Enter` now keeps it, as in a chat, and
  `Shift-Enter` starts a new line. `Esc` still keeps it too. Where the
  terminal does not tell `Shift-Enter` from `Enter`, `Alt-Enter` or `ctrl-j`
  starts a line. To get the old keys back, put this in
  `~/.config/mog/config.toml`:

  ```toml
  [keys.edit]
  save = "Esc"
  newline = ["Enter", "Shift+Enter", "Alt+Enter", "Ctrl+j"]
  ```

### Added

- This changelog. Each release's notes on GitHub start with its section.

## 0.12.0 — 2026-12-11

### Added

- Zoom in the picture viewer: `+` and `-` by steps of 1.25, `=` back to the
  starting size. `viewer-zoom` in the config sets that size; the next picture
  opens at the last zoom used. Zooming stays sharp: a diagram is drawn again
  at a larger scale once the zoom settles, and until then the terminal
  stretches the picture it has, so nothing is sent while you zoom.

## 0.11.1 — 2026-12-10

### Changed

- `r` no longer reloads the file; reloading is automatic, and `ctrl-l` now
  redraws and reloads. The `reload` action can still be bound in the config.

## 0.11.0 — 2026-12-10

### Added

- The picture viewer: a click on a diagram or picture, or `alt-z` for the one
  nearest the cursor, shows it at its natural size, its text as large as the
  terminal's, the spot clicked staying in place. A drag, `hjkl` or the wheel
  move around it, `y` copies its source, and a click or `alt-z` again goes
  back.

## 0.10.3 — 2026-12-10

### Changed

- `q` asks first when annotations are not sent yet; `ZZ` sends them and
  quits; `ZQ` and `ctrl-c` quit at once.

## 0.10.0 to 0.10.2 — 2026-12-10

### Changed

- Keys as in vim, without the obstacles: a cursor, normal, insert and visual
  modes, annotation bands edited with vim's commands, the page's own keys
  moved to `ctrl-` and `alt-`, and help on `?`, `F1` or `alt-/`.
- Restarts and resumes are safe across upgrades: a newer mog reads every
  older saved state.
