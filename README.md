# mog

A mongrel Markdown pager for the terminal. Large headings, Mermaid diagrams
and local images are drawn as pictures with the
[Kitty graphics protocol](https://sw.kovidgoyal.net/kitty/graphics-protocol/);
everything else stays ordinary text you can select, copy and search.

> *mog* (n.): a cat, especially one that does not have a pedigree.

![mog showing sample.md in Rex: picture headings, a Mermaid diagram, styled text, a table and an image](docs/screenshot.png)

## Status

An experiment. It has only been tried in [Rex](https://www.superlogical.com/rex)
on macOS. Other terminals with Kitty graphics may work but are untested.
Without graphics support, or with `-no-images`, it falls back to styled text.

## Install

Requires Go 1.27 or later.

```sh
go install github.com/dmotylev/mog@latest
```

Mermaid diagrams need [mermaid-cli](https://github.com/mermaid-js/mermaid-cli)
and a Chrome or Chromium it can drive:

```sh
npm install -g @mermaid-js/mermaid-cli
```

On macOS, mog points mmdc at `/Applications/Google Chrome.app` when it is
installed and `PUPPETEER_EXECUTABLE_PATH` is not set.

## Use

```sh
mog README.md
mog - < notes.md
```

| Key | Action |
| --- | --- |
| `j` `k` `↓` `↑` `Enter` | Scroll a line |
| `Space` `f` `b` `PgDn` `PgUp` | Scroll a page |
| `d` `u` | Scroll half a page |
| `g` `G` `Home` `End` | Go to start or end |
| `/` `n` `N` | Search, next, previous |
| `r` | Reload the file |
| `q` | Quit |

| Flag | Meaning |
| --- | --- |
| `-theme NAME` | Mermaid theme: `term` (default, built from the terminal's colours), `auto` (`dark` or `default` by background), or any mmdc theme such as `forest` or `neo-dark` |
| `-mmdc PATH` | mermaid-cli to run (default `$MMDC`, then `mmdc` on `PATH`) |
| `-font FILE` | TTF, OTF or TTC font for headings (default Go Bold) |
| `-no-images` | Text only |
| `-dump COLS` | Print the text layout and exit |

## What is drawn how

| Markdown | Rendered as |
| --- | --- |
| `#` and `##` headings | Pictures 3 and 2 rows tall, with the real text underneath so copying still works |
| ` ```mermaid ` blocks | Pictures rendered by mmdc, scaled to fit the pane |
| An image alone in a paragraph | Picture from a local PNG, JPEG, GIF, WebP, BMP or TIFF file |
| Images inside text, remote images, SVG | `[image: alt]` text; nothing is fetched from the network |
| Everything else | Styled text: emphasis, code, links, lists, quotes, tables |

Headings fall back to text when the font lacks a glyph, for example CJK.

## Probe your terminal

`kitty_probe.py` checks the features mog relies on:

```sh
python3 kitty_probe.py auto     # replies and cursor checks
python3 kitty_probe.py visual   # pictures to inspect, scroll and select
python3 kitty_probe.py resize   # reports cell size as you resize
```

## Develop

```sh
npm install                     # local mmdc for the optional test
go test ./...
MMDC=node_modules/.bin/mmdc go test -run Mermaid ./...
go run . sample.md
```

## License

MIT
