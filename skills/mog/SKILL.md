---
name: mog
license: MIT
description: Show the user a Markdown file, document, plan, report or Mermaid diagram in a terminal pane beside you with mog, instead of pasting it into the chat. Use when the user asks to see, show, open, preview or read a Markdown file or diagram, or when a long answer would read better as a document. For showing files, use this instead of the rex skill. Only for agents that know they run in a terminal session (a CLI or TUI agent); not for web or desktop chats.
---

# Showing documents with mog

Use this only when you know you run in a terminal. Then run mog straight
away; do not check the terminal or Rex first, mog does that itself.

```sh
mog --pane path/to/doc.md        # opens a pane on the right, prints its block ID
```

- It returns at once. Tell the user it is open; `q` closes it, `?` lists keys.
- You do not need a session or pane ID; mog finds them. Do not ask the user
  for one.
- If it fails, the error says what to do instead. "Cannot reach the Rex
  server" means a sandbox blocks it: rerun the same command with escalated
  permissions. Outside Rex, give the user `mog path/to/doc.md` to run in
  their own terminal.

## Options

- `--pane=below` (or `left`, `above`, `tab`) places it elsewhere.
- mog reloads the file when it changes. Open it once and keep editing it; do
  not open a new pane per change.
- Generated Markdown: write it to a file and show the file, or pipe it:
  `some-command | mog --pane`.
- To close it later, use the printed ID: `rex block close "$id"`. Never close
  your own pane (`$REX_BLOCK`).
- `mog --dump 100 FILE` prints the plain text layout, if you need to read it.

## What renders well

`#` and `##` headings become large pictures, ` ```mermaid ` blocks become
diagrams, and images alone in a paragraph are drawn from local files. Tables,
task lists, quotes and fenced code with a language are styled. A diagram often
says more than a long list of steps.
