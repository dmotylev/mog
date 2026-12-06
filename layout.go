package main

import (
	"fmt"
	"strings"

	"github.com/rivo/uniseg"
	"github.com/yuin/goldmark"
	"github.com/yuin/goldmark/ast"
	"github.com/yuin/goldmark/extension"
	east "github.com/yuin/goldmark/extension/ast"
	"github.com/yuin/goldmark/text"
)

// Style is comparable so that runs of equally styled cells can be merged.
type Style struct {
	bold, italic, strike, under, code, dim bool
	accent                                 bool
	link                                   string
}

// Cell is one grapheme cluster.
type Cell struct {
	s  string
	w  int
	st Style
}

type Line struct {
	cells []Cell
	src   int  // index of the top-level block, used to anchor scrolling
	fill  bool // extend the code background to the block width
	fillW int
}

func (l Line) plain() string {
	var b strings.Builder
	for _, c := range l.cells {
		b.WriteString(c.s)
	}
	return b.String()
}

// Placed is an image covering rows x cols cells at (line, col) of the document.
type Placed struct {
	line, col, rows, cols int
	img                   *Img
}

// Frag is a laid-out piece of the document.
type Frag struct {
	lines  []Line
	images []Placed
}

func (f *Frag) append(g Frag) {
	for _, p := range g.images {
		p.line += len(f.lines)
		f.images = append(f.images, p)
	}
	f.lines = append(f.lines, g.lines...)
}

func (f *Frag) blank() { f.lines = append(f.lines, Line{}) }

func (f Frag) prefix(first, rest []Cell) Frag {
	for i := range f.lines {
		p := rest
		if i == 0 {
			p = first
		}
		f.lines[i].cells = append(append([]Cell{}, p...), f.lines[i].cells...)
		if f.lines[i].fill {
			f.lines[i].fillW += width(p)
		}
	}
	for i := range f.images {
		f.images[i].col += width(rest)
	}
	return f
}

func width(cs []Cell) int {
	n := 0
	for _, c := range cs {
		n += c.w
	}
	return n
}

// clean drops control characters so documents cannot inject escape sequences.
func clean(s string) string {
	s = strings.ReplaceAll(s, "\t", "    ")
	return strings.Map(func(r rune) rune {
		if r < 0x20 || r >= 0x7f && r < 0xa0 {
			return -1
		}
		return r
	}, s)
}

func cells(s string, st Style) []Cell {
	var out []Cell
	g := uniseg.NewGraphemes(clean(s))
	for g.Next() {
		out = append(out, Cell{g.Str(), g.Width(), st})
	}
	return out
}

var hardBreak = Cell{s: "\n"}

// wrap breaks cells greedily at spaces, splitting words that are too long.
func wrap(cs []Cell, w int) [][]Cell {
	w = max(w, 1)
	var out [][]Cell
	var line, word []Cell
	flushWord := func() {
		if len(word) == 0 {
			return
		}
		if width(line)+width(word) > w && len(line) > 0 {
			out = append(out, trimRight(line))
			line = nil
		}
		for _, c := range word {
			if width(line)+c.w > w && len(line) > 0 {
				out = append(out, line)
				line = nil
			}
			line = append(line, c)
		}
		word = nil
	}
	for _, c := range cs {
		switch c.s {
		case "\n":
			flushWord()
			out = append(out, trimRight(line))
			line = nil
		case " ":
			flushWord()
			if len(line) > 0 && width(line) < w {
				line = append(line, c)
			}
		default:
			word = append(word, c)
		}
	}
	flushWord()
	if len(line) > 0 || len(out) == 0 {
		out = append(out, trimRight(line))
	}
	return out
}

func trimRight(cs []Cell) []Cell {
	for len(cs) > 0 && cs[len(cs)-1].s == " " {
		cs = cs[:len(cs)-1]
	}
	return cs
}

// Layouter turns Markdown into a Frag. Heading and diagram hooks may be nil,
// in which case text is used.
type Layouter struct {
	src     []byte
	heading func(text string, level, width int) (Frag, bool)
	diagram func(source string, width int) (frag Frag, note string)
	picture func(dest string, width int) (frag Frag, note string)
}

var parser = goldmark.New(goldmark.WithExtensions(extension.GFM)).Parser()

func (l *Layouter) layout(w int) Frag {
	doc := parser.Parse(text.NewReader(l.src))
	var f Frag
	i := 0
	for n := doc.FirstChild(); n != nil; n = n.NextSibling() {
		if i > 0 {
			f.lines = append(f.lines, Line{src: i - 1})
		}
		b := l.block(n, w)
		for k := range b.lines {
			b.lines[k].src = i
		}
		f.append(b)
		i++
	}
	return f
}

func (l *Layouter) children(n ast.Node, w int, tight bool) Frag {
	var f Frag
	for c := n.FirstChild(); c != nil; c = c.NextSibling() {
		if c != n.FirstChild() && !tight {
			f.blank()
		}
		f.append(l.block(c, w))
	}
	return f
}

func textFrag(cs []Cell, w int) Frag {
	var f Frag
	for _, ln := range wrap(cs, w) {
		f.lines = append(f.lines, Line{cells: ln})
	}
	return f
}

func (l *Layouter) block(n ast.Node, w int) Frag {
	w = max(w, 1)
	switch n := n.(type) {
	case *ast.Heading:
		in := l.inline(n, Style{bold: true, accent: true, under: n.Level <= 2, italic: n.Level >= 5})
		if n.Level <= 2 && l.heading != nil {
			if f, ok := l.heading(Line{cells: in}.plain(), n.Level, w); ok {
				return f
			}
		}
		return textFrag(in, w)
	case *ast.Blockquote:
		bar := cells("│ ", Style{dim: true})
		return l.children(n, w-2, false).prefix(bar, bar)
	case *ast.List:
		return l.list(n, w)
	case *ast.ThematicBreak:
		return textFrag(cells(strings.Repeat("─", w), Style{dim: true}), w)
	case *ast.FencedCodeBlock:
		code := rawLines(n, l.src)
		if strings.EqualFold(string(n.Language(l.src)), "mermaid") && l.diagram != nil {
			f, note := l.diagram(code, w)
			if len(f.lines) > 0 {
				return f
			}
			f = textFrag(cells(note, Style{dim: true, italic: true}), w)
			f.append(codeFrag(code, w))
			return f
		}
		return codeFrag(code, w)
	case *ast.CodeBlock:
		return codeFrag(rawLines(n, l.src), w)
	case *ast.HTMLBlock:
		var f Frag
		for _, s := range strings.Split(strings.TrimRight(rawLines(n, l.src), "\n"), "\n") {
			f.append(textFrag(cells(s, Style{dim: true}), w))
		}
		return f
	case *east.Table:
		return l.table(n, w)
	case *ast.Paragraph, *ast.TextBlock:
		if img := l.standalone(n); img != nil && l.picture != nil {
			f, note := l.picture(string(img.Destination), w)
			if len(f.lines) > 0 {
				return f
			}
			if note != "" {
				f = textFrag(cells(note, Style{dim: true, italic: true}), w)
			}
			f.append(textFrag(l.inline(n, Style{}), w))
			return f
		}
		return textFrag(l.inline(n, Style{}), w)
	}
	if n.HasChildren() && n.FirstChild().Type() == ast.TypeBlock {
		return l.children(n, w, false)
	}
	return textFrag(l.inline(n, Style{}), w)
}

// standalone returns the image when it is all a paragraph holds, possibly
// inside a link, ignoring surrounding whitespace.
func (l *Layouter) standalone(n ast.Node) *ast.Image {
	var found *ast.Image
	for c := n.FirstChild(); c != nil; c = c.NextSibling() {
		inner := ast.Node(c)
		if link, ok := c.(*ast.Link); ok && link.ChildCount() == 1 {
			inner = link.FirstChild()
		}
		switch x := inner.(type) {
		case *ast.Image:
			if found != nil {
				return nil
			}
			found = x
		case *ast.Text:
			if strings.TrimSpace(string(x.Value(l.src))) != "" {
				return nil
			}
		default:
			return nil
		}
	}
	return found
}

func rawLines(n ast.Node, src []byte) string {
	var b strings.Builder
	for i := 0; i < n.Lines().Len(); i++ {
		s := n.Lines().At(i)
		b.Write(s.Value(src))
	}
	return b.String()
}

func codeFrag(code string, w int) Frag {
	var f Frag
	st := Style{code: true}
	for _, s := range strings.Split(strings.TrimRight(code, "\n"), "\n") {
		// Split rather than word-wrap: spacing in code is significant.
		rest := cells(s, st)
		for first := true; first || len(rest) > 0; first = false {
			n, used := 0, 0
			for n < len(rest) && (n == 0 || used+rest[n].w <= w-2) {
				used += rest[n].w
				n++
			}
			ln := append(cells(" ", st), rest[:n]...)
			rest = rest[n:]
			f.lines = append(f.lines, Line{cells: ln, fill: true, fillW: w})
		}
	}
	return f
}

func (l *Layouter) list(n *ast.List, w int) Frag {
	var f Frag
	num := n.Start
	for c := n.FirstChild(); c != nil; c = c.NextSibling() {
		mark := "• "
		if n.IsOrdered() {
			mark = fmt.Sprintf("%d. ", num)
			num++
		}
		m := cells(mark, Style{accent: true})
		pad := cells(strings.Repeat(" ", width(m)), Style{})
		if c != n.FirstChild() && !n.IsTight {
			f.blank()
		}
		item := l.children(c, w-width(m), n.IsTight)
		if len(item.lines) == 0 {
			item.blank()
		}
		f.append(item.prefix(m, pad))
	}
	return f
}

func (l *Layouter) inline(n ast.Node, st Style) []Cell {
	var out []Cell
	for c := n.FirstChild(); c != nil; c = c.NextSibling() {
		s := st
		switch c := c.(type) {
		case *ast.Text:
			out = append(out, cells(string(c.Value(l.src)), s)...)
			if c.HardLineBreak() {
				out = append(out, hardBreak)
			} else if c.SoftLineBreak() {
				out = append(out, cells(" ", s)...)
			}
		case *ast.String:
			out = append(out, cells(string(c.Value), s)...)
		case *ast.CodeSpan:
			s.code = true
			out = append(out, l.inline(c, s)...)
		case *ast.Emphasis:
			if c.Level == 1 {
				s.italic = true
			} else {
				s.bold = true
			}
			out = append(out, l.inline(c, s)...)
		case *east.Strikethrough:
			s.strike = true
			out = append(out, l.inline(c, s)...)
		case *ast.Link:
			s.under, s.link = true, safeURL(string(c.Destination))
			out = append(out, l.inline(c, s)...)
		case *ast.AutoLink:
			s.under, s.link = true, safeURL(string(c.URL(l.src)))
			out = append(out, cells(string(c.Label(l.src)), s)...)
		case *ast.Image:
			s.dim = true
			out = append(out, cells("[image: ", s)...)
			out = append(out, l.inline(c, s)...)
			out = append(out, cells("]", s)...)
		case *east.TaskCheckBox:
			box := "☐ "
			if c.IsChecked {
				box = "☑ "
			}
			out = append(out, cells(box, s)...)
		case *ast.RawHTML:
			s.dim = true
			for i := 0; i < c.Segments.Len(); i++ {
				seg := c.Segments.At(i)
				out = append(out, cells(string(seg.Value(l.src)), s)...)
			}
		default:
			out = append(out, l.inline(c, s)...)
		}
	}
	return out
}

func safeURL(u string) string {
	u = clean(u)
	for _, p := range []string{"http://", "https://", "mailto:"} {
		if strings.HasPrefix(strings.ToLower(u), p) {
			return u
		}
	}
	return ""
}

func (l *Layouter) table(t *east.Table, w int) Frag {
	var rows [][][]Cell
	for r := t.FirstChild(); r != nil; r = r.NextSibling() {
		_, head := r.(*east.TableHeader)
		var row [][]Cell
		for c := r.FirstChild(); c != nil; c = c.NextSibling() {
			row = append(row, l.inline(c, Style{bold: head}))
		}
		rows = append(rows, row)
	}
	n := len(t.Alignments)
	ws := make([]int, n)
	for i := range ws {
		ws[i] = 1
	}
	total := 3*n + 1
	for _, row := range rows {
		for i := 0; i < n && i < len(row); i++ {
			ws[i] = max(ws[i], width(row[i]))
		}
	}
	for _, x := range ws {
		total += x
	}
	for total > w { // shrink the widest column
		k := 0
		for i := range ws {
			if ws[i] > ws[k] {
				k = i
			}
		}
		if ws[k] <= 3 {
			break // cannot fit; the pager clips it
		}
		ws[k]--
		total--
	}
	dim := Style{dim: true}
	rule := func(a, b, c string) Line {
		parts := make([]string, n)
		for i, x := range ws {
			parts[i] = strings.Repeat("─", x+2)
		}
		return Line{cells: cells(a+strings.Join(parts, b)+c, dim)}
	}
	var f Frag
	f.lines = append(f.lines, rule("┌", "┬", "┐"))
	for ri, row := range rows {
		col := make([][][]Cell, n)
		h := 1
		for i := range col {
			if i < len(row) {
				col[i] = wrap(row[i], ws[i])
				h = max(h, len(col[i]))
			}
		}
		for y := 0; y < h; y++ {
			ln := cells("│", dim)
			for i := range col {
				var c []Cell
				if y < len(col[i]) {
					c = col[i][y]
				}
				gap := max(ws[i]-width(c), 0)
				left := 0
				switch t.Alignments[i] {
				case east.AlignRight:
					left = gap
				case east.AlignCenter:
					left = gap / 2
				}
				ln = append(ln, cells(strings.Repeat(" ", left+1), Style{})...)
				ln = append(ln, c...)
				ln = append(ln, cells(strings.Repeat(" ", gap-left+1), Style{})...)
				ln = append(ln, cells("│", dim)...)
			}
			f.lines = append(f.lines, Line{cells: ln})
		}
		if ri == 0 {
			f.lines = append(f.lines, rule("├", "┼", "┤"))
		}
	}
	f.lines = append(f.lines, rule("└", "┴", "┘"))
	return f
}
