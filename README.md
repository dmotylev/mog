# mog

[![CI](https://github.com/dmotylev/mog/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/dmotylev/mog/actions/workflows/ci.yml)
[![Release](https://github.com/dmotylev/mog/actions/workflows/release.yml/badge.svg)](https://github.com/dmotylev/mog/actions/workflows/release.yml)
[![Latest release](https://img.shields.io/github/v/release/dmotylev/mog)](https://github.com/dmotylev/mog/releases/latest)
[![License: MIT](https://img.shields.io/github/license/dmotylev/mog)](LICENSE)

A mongrel Markdown pager for the terminal. Large headings, Mermaid diagrams
and images, local or on the web, are drawn as pictures with the
[Kitty graphics protocol](https://sw.kovidgoyal.net/kitty/graphics-protocol/);
everything else stays ordinary text you can select, copy and search.

Beside an AI coding agent in [Rex](https://www.superlogical.com/rex), mog is
where you read what the agent writes. The agent opens its plans, reports and
diagrams in a mog pane next to the chat; you highlight passages and annotate
them, and one key pastes all your annotations, with the text they are about
and its line numbers, back into the agent's prompt.

> *mog* (n.): a cat, especially one that does not have a pedigree.

![mog showing sample.md in Rex, half in a dark theme and half in a light one: picture headings, a Mermaid diagram, styled text, an annotation, a change since last read, tables and pictures](docs/screenshot-20261210-1043.png)

## Status

An experiment. Tested in [Rex](https://www.superlogical.com/rex) and
[Ghostty](https://ghostty.org) 1.4 on macOS. Other terminals with Kitty
graphics, such as kitty and WezTerm, may work but are untested; run
`kitty_probe.py` (see below) to check yours.
Without graphics support, or with `--no-images`, it falls back to styled text.
What changed in each release: [CHANGELOG.md](CHANGELOG.md).

Mermaid diagrams are rendered in-process by
[merman](https://github.com/Latias94/merman), a Rust port of Mermaid, so no
Node.js or browser is needed. It measures text with your system fonts.

## Install

With [Homebrew](https://brew.sh), on macOS (Apple silicon) or Linux:

```sh
brew install dmotylev/tap/mog
```

Or download a binary for macOS on Apple silicon, or Linux on x86-64 or arm64,
from [Releases](https://github.com/dmotylev/mog/releases), and put `mog`
somewhere on your `PATH`, with `mog.minisig2` beside it. Each archive has a
build provenance attestation, and from 0.9 each `mog` is signed with
[Minisign](https://jedisct1.github.io/minisign/) 2, whose SLH-DSA signatures
are expected to hold even against quantum computers:

```sh
gh attestation verify mog-*.tar.gz --repo dmotylev/mog
minisign -Vm mog -P U0xFmC9VMlPlLS/6Ps9neeZra78XJcDs47DjRyf5oALL307KDREXC/67
```

Or build it with Rust 1.95 or later:

```sh
cargo install --git https://github.com/dmotylev/mog
```

After an upgrade, `mog --restart` starts every running mog again as the new
version, in place, with its files, views and unsent annotations. Mogs from
before 0.8 do not know it: quit and open those again. From 0.10.2, a mog
first asks the new one whether it can take over; if it cannot, the mog
keeps running and says so, and nothing is lost.

A running mog notices a new mog installed and says so. With
`restart-on-upgrade = true` in the settings, it starts again as it by
itself, once you are not writing an annotation, but only as a newer release
signed with the maintainer's key, owned by you or the system and not
writable by others. Builds of your own are not signed: for those, use
`mog --restart`.

## Use

```sh
mog README.md
mog - < notes.md
some-command | mog
```

| Key | Action |
| --- | --- |
| `h` `j` `k` `l` and the arrows, `Enter` | Move the cursor, as in vim; the view follows it |
| `w` `b` `e` `W` `B` `E` | Next word, back a word, end of the word; the capitals go by WORD, anything between blanks |
| `0` `^` `$` | Start of the line, its first character, its end |
| `{` `}` | Previous and next blank line |
| `f` `F` `t` `T`, then a character; `;` `,` | Onto it or up to it on the line, forward or back; repeat, or repeat the other way |
| `ctrl-e` `ctrl-y` | Scroll the view a line, the cursor staying put while it can |
| `ctrl-d` `ctrl-u` | Down or up half a page |
| `ctrl-f` `ctrl-b` `Space` `PgDn` `PgUp` | Down or up a page |
| `gg` `G` `Home` `End` | Go to the start or end |
| `/` `n` `N` | Search from the cursor, next and previous match; matches are highlighted |
| `v` `V` | Select from the cursor as it moves, by characters or by whole lines; the same key again, or `Esc`, stops |
| `y` | Copy the selection (OSC 52) |
| `gn` | Select the search match under the cursor, or the next one |
| Drag with the mouse | Select; letting go copies (OSC 52). The selection scrolls with the text |
| Drag in a table | Inside one cell, selects that cell's text only; across cells, whole cells, copied as tab-separated values that paste into a spreadsheet |
| Double-click a table cell | Copy the cell; on a header, its whole column. Triple-click copies the row |
| Mouse wheel | Scroll three lines |
| `Esc` | Clear the search highlight and the selection |
| Click | Put the cursor there |
| Click a diagram or picture, or `alt-z` | Show it on its own, at full size, the spot clicked staying under the mouse: `+` `-` zoom, `=` goes back to the starting size, `hjkl`, the wheel or a drag move around it, `y` copies its source, and a click or `alt-z` again goes back |
| `s` | Switch between the page and its Markdown source |
| `alt-c` | Centre pictures, diagrams and tables, or align them left |
| `Tab` | List the open files, starting at the one shown before: `Tab` `Shift-Tab` `j` `k` `gg` `G` move, `Enter` or a click shows one, `x` closes it, `o` moves it out, `Esc` goes back |
| `[` `]` | Previous and next file |
| `ctrl-w` | Close the file; closing the last one quits |
| `ctrl-o` | Move the file to a Rex pane of its own (also in the list) |
| `ctrl-l` | Redraw the screen and reload the file (reloading is also automatic when it changes) |
| `?` `F1` `alt-/` | Show the keys, by what they do, those in force where you are first; `/` there searches them. While writing an annotation, `F1` or `alt-/` |
| `q` | Quit; with annotations not sent yet, it asks first, and `q` again quits |
| `ZZ` | Send the annotations, then quit, as vim writes and quits |
| `ZQ` `ctrl-c` | Quit at once, dropping annotations not sent |

Counts work as in vim: `5j`, `3ctrl-d`.

| Option | Meaning |
| --- | --- |
| `-t`, `--theme NAME` | Mermaid theme: `term` (default, built from the terminal's colours), `auto` (`dark` or `default` by background), or a Mermaid theme such as `forest` or `neutral` |
| `--font FILE` | TTF, OTF or TTC font for headings (default Go Bold) |
| `--no-images` | Text only |
| `--pane[=WHERE]` | Open in a Rex pane, `right` (default), `left`, `above` or `below`, or a new `tab`; see below |
| `--width COLS`, `--height ROWS` | With `--pane`, the new pane's width beside, or height above or below, in cells |
| `--size PCT` | With `--pane`, the new pane's share of the split in percent: its width beside, its height above or below (default 50) |
| `--new` | With `--pane`, open a pane of its own, which other files do not go to |
| `--close FILE` | Close FILE in the mog pane of this Rex tab, leaving its other files |
| `--review` | Show FILE and ask for your review: it is marked until you answer; see below |
| `--list` | List the files open in the mog panes of this Rex tab, with what there is to know about each; with `--json`, as JSON |
| `-c`, `--config FILE` | Settings file (default `~/.config/mog/config.toml`) |
| `--restart` | Restart every running mog in place as the mog now installed, keeping its files, views and annotations: after an upgrade |
| `--resume ID` | Bring back a mog that Rex closed, as Rex does after a restart; see below |
| `--print-config` | Print a settings file with every setting, style and key at its default, commented out |
| `--dump COLS` | Print the text layout and exit |

### Settings

Every key is optional, and command-line options win. `mog --print-config`
prints them all, at their defaults and commented out, to start from:
`mog --print-config > ~/.config/mog/config.toml`.

```toml
# ~/.config/mog/config.toml
theme = "term"
font = "~/Library/Fonts/Inter-Bold.ttf"   # relative paths start at this file
images = true
pane = "right"   # always open in a Rex pane; ignored outside Rex
width = 90       # a new pane's width in columns, right or left of this one
height = 20      # its height in rows, above or below
size = 40        # or its share of the split in percent, where those are not set
reuse = true     # show files in the mog pane already open in the Rex tab
centre = true    # centre pictures, diagrams and tables; c toggles it
viewer-zoom = 1.5  # how large a clicked picture opens; 1 has its text as large as the terminal's

[styles]         # was [colours], which still works
highlight = "#ffd628"            # behind annotated text: a tint
current = "bold brightwhite red" # the current search match
selection = "italic reverse"

[keys.page]      # also [keys.list] and [keys.edit]
send-annotations = ["S", "Cmd+S"]   # Cmd+S is Cmd+Shift+s
quit = "q"       # one key or a list; [] unbinds the action
```

A pane opened with `width` or `height` is sized once Rex has laid it out,
balancing included. Rex keeps the border between panes as a share of the
split, so with the session open in two Rex windows of different sizes, the
pane is exact in the one that showed it last and in proportion in the other.

#### Styles

`[styles]` sets how mog marks text, in Git's colour syntax: effects
(`bold`, `dim`, `italic`, `ul`, `blink`, `reverse`, `strike`), then a text
colour and a background, each a name (`red`, `brightred`, `normal` for
none), a number from 0 to 255 or `#rrggbb`, so `normal yellow` is a yellow
background under the text's own colour. A lone `#rrggbb` is a tint, a
background mixed into the terminal's own, which is how the defaults look
right on light and dark themes alike; a lone name, as in Git, colours the
text.

| Style | Marks | Default |
| --- | --- | --- |
| `highlight` | Annotated text | `#ffd628` |
| `band` | Annotation bands | `#aa8700` |
| `editing` | The text of the annotation being written | `bold brightwhite red` |
| `match` | Search matches | `black yellow` |
| `current` | The current search match | `bold brightwhite red` |
| `added` | Text new since you last read the file | `#3cc85a` |
| `removed` | Text gone since then, always struck through | `#e64646` |
| `selection` | The mouse selection | `reverse` |

#### Keys

An action named under `[keys.page]`, `[keys.list]` or `[keys.edit]` gets the
keys given instead of its defaults; a key bound there is taken from any
other action that had it. `?` and the hints show the keys in force. A
mistake, such as an unknown action, is reported when mog starts.

Keys use the [keybinds syntax](https://github.com/rhysd/keybinds-rs/blob/main/doc/binding_syntax.md):
`a`, `G` (Shift+g), `Ctrl+d`, `Alt+x`, `Cmd+S`, `Shift+Enter`, `PageDown`,
and sequences such as `g g`. Write Shift as a capital letter, or as the
character it types (`?`), except with named keys. Cmd and Option reach mog
only if Rex does not use the combination itself.

| Mode | Actions |
| --- | --- |
| `page` | `down` `up` `left` `right` `visual` `visual-line` `yank` `select-match` `word` `word-back` `word-end` `big-word` `big-word-back` `big-word-end` `line-start` `first-char` `line-end` `paragraph` `paragraph-back` `find` `find-back` `till` `till-back` `find-again` `find-again-back` `scroll-down` `scroll-up` `half-down` `half-up` `page-down` `page-up` `top` `bottom` `search` `next-match` `prev-match` `clear` `source` `view` `centre` `reload` `redraw` `list-files` `prev-file` `next-file` `close-file` `pop-out` `annotate` `toggle-annotations` `send-annotations` `copy-annotations` `delete-annotations` `delete-all-annotations` `undo-delete` `redo-delete` `reviewed` `next-change` `prev-change` `toggle-changes` `flip-pictures` `mark-read` `help` `quit` `send-and-quit` `quit-now` |
| `list` | `down` `up` `next` `prev` `top` `bottom` `show` `close-file` `pop-out` `back` |
| `band` | `insert` `append` `insert-start` `append-end` `open-below` `open-above` `delete-char` `delete-char-back` `replace` `delete` `change` `delete-to-end` `change-to-end` `put` `put-before` `undo` `redo` |
| `edit` | `save` `newline` `left` `right` `word-back` `word` `up` `down` `line-start` `line-end` `delete-back` `delete-forward` `delete-word-back` `delete-line-start` `delete-line-end` |

The names before 0.7, `comment`, `toggle-comments` and `send-comments`, still
work.

## With an AI agent

### Teach your agent

mog ships an [agent skill](skills/mog/SKILL.md) that tells coding agents when
and how to show documents with it. Install it for Claude Code, Codex, Cursor
and other agents with the GitHub CLI:

```sh
gh skill install dmotylev/mog mog
```

Or point an agent at `mog --skill`, which prints the same skill. Opening a pane needs
Rex; elsewhere mog's error tells the agent to give you a `mog` command to
run instead.

### Show documents beside the agent

`--pane` opens mog in a new pane next to the current one and returns at once,
printing the pane's block ID. Quitting mog closes the pane. If the Rex tab
already has a mog pane, the file opens there instead, next to the files it
already shows, and that pane is focused; `Tab` lists them and `[` `]` step
through them, `ctrl-w` closes one and `ctrl-o` moves one to a pane of its own.
`--new` or `reuse = false` opens a pane per file. Piped input
works too; mog keeps it in a private temporary file that it deletes after
reading.
mog reloads a file that changes, so the pane stays current while the file is
being edited.

This makes it a way for a coding agent running in Rex to show you a document:

```sh
mog --pane docs/design.md            # show a file beside the agent
mog --pane=below CHANGES.md          # or below it
generate-report | mog --pane         # show generated Markdown
mog --pane --review plan.md          # show a file and ask for a review
mog --list                           # the files open, one a line
mog --close notes.md                 # close one file, keep the others
rex block close "$(mog --pane notes.md)"   # the printed ID closes the pane
```

### Annotate

When the agent shows you a document, you can answer it passage by passage.

Select some text, or put the cursor on a word, and press `a`. A band opens
under it, across the pane, and you write your annotation there, in insert
mode. As in a chat, `Enter` keeps it and goes back to normal mode, on the
band, and so does `Esc`; `Shift-Enter` starts a new line, or `Alt-Enter` or
`ctrl-j` where the terminal does not tell Shift-Enter from Enter. The keys of
a shell prompt move and delete: the arrows, `Alt-←` `Alt-→` by words, `Home`
`End` or `ctrl-a` `ctrl-e`, `ctrl-w` the word before, `ctrl-u` and `ctrl-k`
to the line's start and end.

The page is read-only; a band is text you edit as in vim. With the cursor
on a band, the motions you move with on the page move in it, `v` and `V`
select in it, and vim's commands change it. Off a band, the same keys keep
their page meanings. Annotate as many passages, in as many files, as you
like. The annotated text stays tinted; `a` on it, or a click on its band,
edits the annotation again.

| On a band | Action |
| --- | --- |
| `i` `a` `I` `A` `o` `O` | Write before or after the cursor, at the line's start or end, or on a new line below or above |
| `x` `X` | Delete the character, or the one before |
| `r` | Replace the character with the next one typed; `3rx` three of them |
| `d` `c` `y` with a motion | Delete, change or copy: `dw`, `c$`, `y}`, `d2j`; twice for whole lines, `dd` `cc` `yy`; `iw` `aw` for a word, as in `ciw` |
| `D` `C` | Delete or change to the line's end |
| `p` `P` | Put what was deleted or copied after or before the cursor; whole lines go below or above |
| `u` `ctrl-r` | Undo and redo |
| `v` `V`, then `d` `x` `c` `y` | Select in the band, and delete, change or copy it |

`y` copies on the page too, with a motion as on a band: `yw`, `y$`, `yy`.
What `y` copies goes to the clipboard as well, so `cmd-v` pastes it while
writing. What `x`, `d` or `c` take stays in mog, for `p`, and leaves your
clipboard alone.
Each annotation is numbered, down the page: the number is in front of the
text and at the start of its band, so you can tell bands apart. The text
of the annotation you are writing stands out in the colours of the current
search match. An annotation left empty is deleted; `u` brings it back.

| Key | Action |
| --- | --- |
| `a` | Annotate the selection, or the word under the cursor; on an annotation's text, edit it |
| `ctrl-a` | Show or hide the annotation bands |
| `ctrl-shift-s` | Paste all annotations, of every file, into the agent's pane |
| `ctrl-s` | Done reviewing this file: paste its annotations, or say there are none |
| `Y` | Copy all annotations, of every file, to the clipboard, as they would be pasted |
| `D` | Delete this file's annotations |
| `ctrl-shift-d` | Delete all annotations, of every file |
| `u` | Bring back the annotations deleted last |
| `ctrl-r` | Delete them again |

`ctrl-shift-s` pastes each file's annotations into the Rex pane that showed you the
file, without pressing Enter there, so you can add to it before sending.
Each annotation comes with the text it is about and its line numbers in the
file. mog then forgets them. Annotations stay with their text when the file
changes, and show in the Markdown source view (`s`) too. An annotation whose
text is gone is still sent, marked as such. Where there is no agent's pane
to paste into, as in a mog you started yourself, `Y` copies them
instead (OSC 52), to paste wherever you like; they stay, to copy or send
again, or to delete with `D` or `ctrl-shift-d` once pasted. On an
annotation's band, `D` and `u` edit its text, as in vim; off it, they act
on annotations. Annotations sent cannot be brought back.

An agent that wants your feedback, not just to show you something, opens
the file with `--review`. The file list marks it `review` until you
answer: by pasting its annotations, with `ctrl-shift-s` or `ctrl-s`, or with `ctrl-s` alone, which
tells the agent you reviewed it with no annotations. Review marks and unsent
annotations come back after Rex restarts.

The bottom left corner shows the mode as a dot `●` in its colour:
blue normal, gold insert while writing an annotation, in the colour of
annotated text, and purple visual (`[marks]` sets another character for each
mode, or none); a search being typed takes the whole line. The colours are
fixed rather than your theme's, whose blue may well be purple, and
`[styles]` sets them as `mode-normal`, `mode-insert` and `mode-visual`;
insert follows `highlight` unless set. A text colour
given as `#rrggbb`, these or yours, is darkened or lightened just enough to
read on your terminal's background, keeping its hue: the pastels stay as they
are on a dark theme and deepen on a light one. The cursor
is a block to move and select with, and a bar to write with: an annotation
or a search. With nothing else to say, at the start and after a key that does
nothing, the bottom line says `alt-/` shows all keys, until the next key.
While you write an annotation it says how to keep it and how to start a line,
and an empty annotation says the same, shortened to fit. In hints, keys are
bold among dim words, as `[styles]` sets `key`.
Before the status, the keys of a command
not finished yet show, as vim's showcmd; the status says, quietly and only
when there is something to say, from all files to this one: how many are
open and how many of them wait for your review, the annotations on this
file and in all, whether this file needs your review, and where you are in
it: `━` is what is on screen, `─` what is above and below it.

```text
●                    2g  3 files  2 to review  1/4 annotations  needs review  ───━━━────
```

### See what changed

mog remembers the version of each file you last read, so when the agent
edits a document you are reading, or one you read yesterday, the page shows
what changed since then, as diffs show it: new text on green, removed text
on red and struck through, where it was. A changed paragraph or list item is compared word by
word and wrapped again. A changed table, code block, heading or diagram
shows its old version above the new one. mog follows the file by its path,
so it does not matter how the agent writes it: in place, or to a copy
renamed over the old file. A picture file replaced under an unchanged
link shows as changed too, and `alt-p` flips changed pictures and diagrams to
how they were: mog keeps a private copy of each local picture up to 8 MB
when you read a file, in its cache, never next to your files.

| Key | Action |
| --- | --- |
| `)` `(` | Next and previous change |
| `alt-d` | Show or hide the changes |
| `alt-p` | Flip changed pictures and diagrams: as they are, or as they were |
| `alt-s` | Mark the file as read, so its changes clear |

The first time mog shows a file, that version is the one you have read.
Sending your annotations with `ctrl-shift-s` marks the files you annotated as read, so
the agent's answer shows as changes to what you annotated. mog cannot
tell who changed a file, so your own edits show too, until you mark them
read. The file list (`Tab`) marks files with unread changes.

The versions are kept in `~/.cache/mog/read` (or under `$XDG_CACHE_HOME`),
readable only by you, and dropped after 30 days unused.

### Come back after Rex restarts

When the Rex server restarts, it brings back your sessions, tabs and panes,
and it can bring back mog in its panes too, with the same files, where you
were in each, and your unsent annotations. mog tells Rex how, with Rex's
[Program Resume Protocol](https://www.superlogical.com/rex/docs/features/session-restore).
Rex only runs programs you trust, so add this rule to Rex's `init.lua`:

```lua
rex.set("resume.trust.mog", { command = { "mog", "--resume", rex.match.id } })
```

`rex config check` lists it with the rules in force. Each mog pane comes
back as it was: its files, where you were in each, the page or source view,
and annotations not yet sent, which still go to the agent's pane. Quitting mog
with `q` means it does not come back; Rex closing the pane does not count.
Piped input is not brought back.

Each mog keeps what it needs in a file of its own in
`~/.local/state/mog/resume` (or under `$XDG_STATE_HOME`), readable only by
you, and deletes it when you quit; files of panes closed otherwise go after
30 days unused. A mog holds a lock on its file while it runs, so
`mog --resume ID` refuses to start a second copy of one that is running.

## What is drawn how

| Markdown | Rendered as |
| --- | --- |
| `#`, `##` and `###` headings | Pictures with letters 2.25, 1.6 and 1.25 times the size of the terminal's text, with the real text underneath so copying still works |
| ` ```mermaid ` blocks | Pictures rendered by merman, scaled to fit the pane |
| An image alone in a paragraph, or a row of them, as badges | Picture from a local PNG, JPEG, GIF, WebP, BMP, TIFF or SVG file, or one at an https address, fetched in the background |
| Images inside text | Pictures one line high, in their place in the text |
| http images, and any picture while it loads or when it cannot be drawn | `[image: alt]` text |
| Fenced code with a language | Text in syntax colours from the terminal's palette, for the languages [bat](https://github.com/sharkdp/bat) knows |
| Everything else | Styled text: emphasis, code, links, lists, tasks, quotes, tables |

Headings fall back to text when the font lacks a glyph, for example CJK.

Pictures at https addresses are fetched with the system's `curl`, in the
background, and kept in `~/.cache/mog/img` for a day. Fetching tells the
picture's host your address, as a browser would; `remote-images = false`
in the config turns it off. mog follows only https, redirects included,
never to an address on your machine or local network, and takes at most
16 MB and 10 seconds a picture.

Pictures keep text underneath: a heading's words, a diagram's Mermaid source,
an image's alt text. Search finds it, and selecting across a picture copies
it; a diagram copies as its full source. mog makes its own selection, so hold
your terminal's modifier key, usually `⌥` on macOS or `Shift`, while dragging
to get the terminal's selection instead.

A diagram too big for the page is drawn smaller there. A click, or `alt-z`
for the one nearest the cursor, shows it filling the pane with its text as
large as the terminal's, or at `viewer-zoom`. Zooming in stays sharp: a
diagram is drawn again at a larger scale, in the background, once the zoom
settles; until then the terminal stretches the picture it has, so zooming
sends nothing over a remote connection. A picture zooms up to its own
pixels sharp, and stretched past them.
Text uses the whole width, with no margins, so copied lines have no added indent.
Pictures have transparent backgrounds, so they sit on the terminal's own
background, including a translucent one such as Rex's Glass style; the text
under them is hidden.

Pictures follow the terminal's colours. When the terminal switches between
dark and light (mode 2031), mog asks for the new colours and redraws. It
also asks every 2 seconds, since a new theme of the same kind sends no notice.

## Similar tools

Other viewers draw Markdown with terminal graphics too. Pick by what you need:

- [smd](https://github.com/ryanlewis/smd): Mermaid, headings and display maths
  as images; recommends Ghostty.
- [Kitty Markdown Viewer](https://github.com/calii23/kitty-markdown-viewer):
  made for kitty, with big headings through kitty's text sizing.
- [markview](https://github.com/luizbafilho/markview): images over Kitty,
  Sixel or iTerm2, with headings in your terminal's font on Ghostty.
- [martty](https://github.com/turchenkoalex/martty): large picture headings,
  for Ghostty.
- [mddog](https://github.com/qu8n/mddog): draws the whole page as images.
- [glowm](https://github.com/atani/glowm): Mermaid inline in iTerm2, kitty and
  Ghostty, with PDF export.
- [yamdview](https://github.com/jordandelbar/yamdview): Mermaid diagrams as
  Kitty images.
- [glow](https://github.com/charmbracelet/glow): styled text in any terminal,
  with a file browser.
- [inlyne](https://github.com/Inlyne-Project/inlyne): a GPU-drawn Markdown
  viewer in its own window.

mog's own angle: everything under a picture stays real text, so headings and
diagrams can be searched and copied (a diagram copies as its Mermaid source),
and `--pane` with the [agent skill](skills/mog/SKILL.md) lets agents show
documents beside the conversation in Rex.

## Probe your terminal

`kitty_probe.py` checks the features mog relies on:

```sh
python3 kitty_probe.py auto     # replies and cursor checks
python3 kitty_probe.py visual   # pictures to inspect, scroll and select
python3 kitty_probe.py resize   # reports cell size as you resize
```

Running mog with `MOG_LOG=FILE` appends the terminal's replies and measured
sizes to `FILE`.

## Develop

```sh
cargo test
cargo run --release -- sample.md
MERMAID_OUT=diagram.png cargo test renders   # save the test diagram
```

CI runs formatting, clippy and tests on macOS and Linux. To release, bump
`version` in `Cargo.toml`, merge, then push a matching tag such as `v0.2.0`;
the release workflow builds the binaries, publishes them, and updates the
Homebrew formula in [dmotylev/homebrew-tap](https://github.com/dmotylev/homebrew-tap)
(this needs the `TAP_TOKEN` secret).

## License

MIT. The bundled Go Bold font is under the Go font license in
[fonts/LICENSE-Go-fonts](fonts/LICENSE-Go-fonts).
