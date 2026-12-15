---
name: mog
license: MIT
description: Show the user a Markdown file, document, plan, report or Mermaid diagram in a Rex terminal pane beside you with mog, instead of pasting it into the chat. Use when the user asks to see, show, open, preview or read a Markdown file or diagram, or when a long answer would read better as a document. To show or preview a file in Rex, use this, not the rex skill; mog needs no session or pane lookup. Only for agents that know they run in a terminal session (a CLI or TUI agent); not for web or desktop chats.
---

# Showing documents with mog

Use this only when you know you run in a terminal. Then run mog straight
away; do not load the rex skill, list sessions or check the terminal first,
mog does that itself.

```sh
mog --pane path/to/doc.md        # opens a pane on the right, prints its block ID
```

- It returns at once. Tell the user it is open; `q` closes it, `?` lists keys.
- You do not need a session or pane ID; mog finds them. Do not ask the user
  for one.
- If it fails, the error says what to do instead. "Cannot reach the Rex
  server" means a sandbox blocks it: rerun the same command with escalated
  permissions. Outside Rex, give the user `mog path/to/doc.md` to run in
  their own terminal. "Several Rex sessions are open" means mog cannot tell
  which pane you run in: rerun with `--session NAME`, the session the user
  is working with you in, from the list the error gives.
- Each time the user asks to see a file, run mog again, even if you opened it
  before: they may have closed the pane, and you cannot tell.
- Showing another file adds it to the mog pane already open, instead of a
  new pane: one pane holds them all. The user switches with Tab (a list) or
  `[` `]`. Say so when you show a second file.
- Keep to that one pane for every document, whatever folder or project it
  comes from and whoever opened the pane. Run plain `mog --pane FILE`; do
  not add `--new` or a placement such as `--pane=below` unless the user asks
  for a separate pane or a place.

## Options

- `--pane=below` (or `left`, `above`, `tab`) places it elsewhere.
- mog reloads the file when it changes. Open it once and keep editing it; do
  not open a new pane per change.
- Generated Markdown: write it to a file and show the file, or pipe it:
  `some-command | mog --pane`.
- `mog --list` prints the files open in the mog panes of this tab, one a
  line: the path, then a tab and any of `shown`, `N unsent annotations`,
  `needs review` and `changed since read`. Use it to see whether a file is
  already shown before opening it again, which files wait for the user's
  review, or which to close when you are done with them. `--list --json`
  gives the same as JSON: `path`, `shown`, `annotations`, `review`, `changed`.
- `mog --close path/to/doc.md` closes one file and leaves the others open.
  `rex block close "$id"`, with the printed ID, closes the pane and all its
  files. Never close your own pane (`$REX_BLOCK`).
- `mog --restart` restarts every running mog in place as the mog now
  installed, keeping its files, views and annotations. Run it after
  upgrading mog, as when you reload your own skills, if the user asks for
  the new version.
- `--new` opens a separate pane, only when the user asks for one.
- A placement only applies when a new pane opens; with a mog pane already
  in the tab, the file goes there.
- `mog --dump 100 FILE` prints the plain text layout, if you need to read it.
- `--review` asks the user to review the file: mog marks it until they
  answer. Use it when you want their feedback on a document, such as a
  plan before you start on it, not every time you show one.

## Annotations from the user

The user can annotate passages in mog and paste them all into your
prompt. They arrive as:

```text
Annotations on /path/to/doc.md:

Lines 12–13:
> the quoted passage

the user's annotation
```

Treat each as feedback on that passage of the file: answer it or change
the file, as the annotation asks. A file the user reviewed with nothing to
say arrives as `Reviewed /path/to/doc.md: no annotations.` The line numbers are in the Markdown
source. "No longer in the file:" means the text changed after the annotation
was made.

## Revising a document

mog can show the user what changed in a Markdown file since they last
read it: new text on green, removed text on red and struck through. It
follows the file by its path, so it sees your changes however you make
them, edited in place or written to a copy and renamed over the old file.

So where it fits, revise the document you showed rather than starting a
new file: the user then reads just your changes instead of the whole
document again. If the file is already shown, mog reloads it by itself;
`mog --pane FILE` brings it to the front. Sending annotations marks the file
as read, so your answer to them is what shows as changed.

## What renders well

`#`, `##` and `###` headings become large pictures, ` ```mermaid ` blocks become
diagrams, and images alone in a paragraph are drawn from local files. Tables,
task lists, quotes and fenced code with a language are styled. A diagram often
says more than a long list of steps.
