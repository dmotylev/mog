---
name: mog
license: MIT
description: Show the user a Markdown document, plan, report or Mermaid diagram in a terminal pane beside you with mog, instead of pasting it into the chat. Use when the user asks to see, show, open, preview or read a Markdown file or diagram, or when a long answer would read better as a document. Opening a pane needs the Rex terminal; elsewhere, give the user a mog command to run.
---

# Showing documents with mog

mog is a Markdown pager. It draws headings, Mermaid diagrams and local images
as pictures and keeps everything else as text the user can search, select and
copy. Inside Rex, `--pane` opens it in a new pane beside you, so you can show
a document while the conversation goes on.

## First, check where you are

- **In Rex** (`REX_BLOCK` is set): use `mog --pane`, as below.
- **Anywhere else**, such as Ghostty or kitty: you cannot open a pane, and
  mog needs a real terminal, which your shell is not. Tell the user to run
  `mog FILE` in a terminal of their own. To read the layout yourself, use
  `mog --dump 100 FILE`.

## Show a file

```sh
mog --pane docs/design.md        # a pane on the right; prints its block ID
mog --pane=below CHANGES.md      # or: left, above, below, tab
```

The command returns at once and prints the pane's block ID, such as
`block:01a2…`. The user reads, scrolls and quits with `q`; the pane closes
when mog quits.

mog reloads the file when it changes. To show work in progress, open it once
and keep editing the file: do not open a new pane for every change.

## Show Markdown you generate

Write it to a file and show that, so it updates as you edit:

```sh
mog --pane /path/to/plan.md
```

For one-off output, pipe it; mog keeps a temporary copy and deletes it when
the pane closes:

```sh
some-command | mog --pane
```

## Close the pane yourself

Keep the printed block ID and close only that pane:

```sh
id=$(mog --pane notes.md)
rex block close "$id"
```

Never close or send keys to your own pane (`$REX_BLOCK`).

## What renders well

- `#` and `##` headings become large pictures; `###` and below stay text.
- ` ```mermaid ` blocks become diagrams. Prefer one diagram to a long list of
  steps or relationships.
- Images alone in a paragraph are drawn from local files; remote images and
  SVG are shown as `[image: alt]`.
- Tables, task lists (`- [ ]`, `- [x]`, `- [/]`, `- [-]`), quotes and code
  blocks with a language are styled.

## Tell the user

After opening a pane, say what you opened and that `q` closes it and `?` lists
the keys. Search with `/`, and `s` switches to the Markdown source.
