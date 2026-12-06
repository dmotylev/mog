// Command mog pages Markdown in a terminal with kitty graphics:
// large headings and Mermaid diagrams are images, the rest is text.
package main

import (
	"context"
	"flag"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"time"
)

func main() {
	if err := run(); err != nil {
		fmt.Fprintln(os.Stderr, "mog:", err)
		os.Exit(1)
	}
}

func run() (err error) {
	mmdc := os.Getenv("MMDC")
	if mmdc == "" {
		mmdc = "mmdc"
	}
	flag.StringVar(&mmdc, "mmdc", mmdc, "mermaid CLI `path` (default $MMDC, then PATH)")
	fontPath := flag.String("font", "", "heading font `file` (TTF, OTF or TTC)")
	theme := flag.String("theme", "term", "mermaid `theme`: term (terminal colours), auto (dark or default),\nor an mmdc theme such as forest, neutral, neo-dark")
	noImages := flag.Bool("no-images", false, "use text only")
	dumpW := flag.Int("dump", 0, "print the text layout at `columns` and exit")
	flag.Usage = func() {
		fmt.Fprintln(os.Stderr, "usage: mog [flags] FILE.md   (- reads stdin)")
		flag.PrintDefaults()
	}
	flag.Parse()
	if flag.NArg() != 1 {
		flag.Usage()
		os.Exit(2)
	}
	if err := validTheme(*theme); err != nil {
		return err
	}
	path := flag.Arg(0)
	load := func() ([]byte, error) { return os.ReadFile(path) }
	if path == "-" {
		data, err := io.ReadAll(os.Stdin)
		if err != nil {
			return err
		}
		load = func() ([]byte, error) { return data, nil }
	}
	src, err := load()
	if err != nil {
		return err
	}
	if *dumpW > 0 {
		l := Layouter{src: src}
		fmt.Print(dump(l.layout(*dumpW)))
		return nil
	}
	var fontData []byte
	if *fontPath != "" {
		if fontData, err = os.ReadFile(*fontPath); err != nil {
			return err
		}
	}
	heads, err := newHeads(fontData)
	if err != nil {
		return fmt.Errorf("font: %w", err)
	}
	ctx, cancel := context.WithCancel(context.Background())
	mer := newMermaid(newAsync(ctx), mmdc)
	defer func() {
		// Give mmdc a moment to shut its browser down.
		cancel()
		done := make(chan struct{})
		go func() { mer.wg.Wait(); close(done) }()
		select {
		case <-done:
		case <-time.After(4 * time.Second):
		}
	}()
	t, err := openTerm()
	if err != nil {
		return err
	}
	defer t.close()
	dir := "."
	if path != "-" {
		dir = filepath.Dir(path)
	}
	p := &Pager{t: t, path: path, dir: dir, load: load, src: src, heads: heads, mer: mer, noImages: *noImages, theme: *theme}
	return p.run()
}
