package main

import (
	"bytes"
	"fmt"
	"image"
	"image/color"
	"os"
	"os/signal"
	"path/filepath"
	"slices"
	"strings"
	"syscall"
	"time"
)

const margin = 2

const colorQuery = "\x1b]10;?\x1b\\\x1b]11;?\x1b\\\x1b[16t"

type Pager struct {
	t        *Term
	path     string
	load     func() ([]byte, error)
	src      []byte
	heads    *Heads
	mer      *Mermaid
	dir      string // resolves relative image paths
	noImages bool
	theme    string

	rows, cols, cw, ch int
	replyW, replyH     int // cell size from CSI 16t
	fg, bg             color.RGBA
	fgOK, bgOK, kitty  bool

	doc    Frag
	top    int
	imgs   map[string]*Img
	nextID int
	placed map[int]bool // image ids with a placement on screen

	query   string
	typing  bool
	match   int
	message string
}

func (p *Pager) reply(r string) {
	if w, c, ok := parseColor(r); ok {
		if w == "10" {
			p.fg, p.fgOK = c, true
		} else {
			p.bg, p.bgOK = c, true
		}
	} else if m := cellRe.FindStringSubmatch(r); m != nil {
		fmt.Sscan(m[1], &p.replyH)
		fmt.Sscan(m[2], &p.replyW)
	} else if strings.HasPrefix(r, "_G") && strings.Contains(r, "i=31") {
		p.kitty = strings.HasSuffix(r, ";OK")
	}
}

// measure reads the window size and reports whether anything changed.
func (p *Pager) measure() bool {
	ws, err := p.t.size()
	if err != nil || ws.Row == 0 || ws.Col == 0 {
		return false
	}
	r, c := int(ws.Row), int(ws.Col)
	w, h := int(ws.Xpixel)/c, int(ws.Ypixel)/r
	if w == 0 || h == 0 {
		w, h = p.replyW, p.replyH
	}
	changed := r != p.rows || c != p.cols || w != p.cw || h != p.ch
	p.rows, p.cols, p.cw, p.ch = r, c, w, h
	return changed
}

func (p *Pager) graphics() bool {
	return p.kitty && !p.noImages && p.cw > 0 && p.ch > 0 && p.bgOK
}

func (p *Pager) image(key string, render func() *image.RGBA) *Img {
	if im := p.imgs[key]; im != nil {
		return im
	}
	p.nextID++
	im := &Img{id: 0x2A0000 + p.nextID, render: render}
	p.imgs[key] = im
	return im
}

func (p *Pager) headingFrag(s string, level, w int) (Frag, bool) {
	cw, ch, fg, bg := p.cw, p.ch, p.fg, p.bg
	if !p.fgOK {
		fg = color.RGBA{255, 255, 255, 255}
		if !dark(bg) {
			fg = color.RGBA{0, 0, 0, 255}
		}
	}
	h, ok := p.heads.plan(s, level, w, cw, ch)
	if !ok {
		return Frag{}, false
	}
	key := fmt.Sprint("h", level, w, cw, ch, hex(fg), hex(bg), s)
	im := p.image(key, func() *image.RGBA { return p.heads.draw(h, cw, ch, fg, bg) })
	var f Frag
	for _, ln := range h.lines {
		// Real text under the opaque image keeps the heading copyable.
		f.lines = append(f.lines, Line{cells: cells(ln, Style{bold: true})})
		for range h.rows - 1 {
			f.blank()
		}
	}
	f.images = []Placed{{rows: len(f.lines), cols: h.cols, img: im}}
	return f, true
}

func (p *Pager) diagramFrag(src string, w int) (Frag, string) {
	bg := p.bg
	t := Theme{name: p.theme, fg: p.fg, bg: bg, fgOK: p.fgOK}
	d := p.mer.get(src, t)
	if d == nil {
		return Frag{}, "rendering diagram…"
	}
	if d.err != nil {
		return Frag{}, "mermaid: " + d.err.Error()
	}
	cw, ch := p.cw, p.ch
	dw, dh, cols, rows := fit(d.img.Bounds(), mermaidScale, w, cw, ch)
	key := fmt.Sprint("m", w, cw, ch, p.mer.key(src, t))
	im := p.image(key, func() *image.RGBA { return scaled(d.img, dw, dh, cols*cw, rows*ch, bg) })
	return Frag{lines: make([]Line, rows), images: []Placed{{rows: rows, cols: cols, img: im}}}, ""
}

func (p *Pager) pictureFrag(dest string, w int) (Frag, string) {
	path, ok := localImage(dest, p.dir)
	if !ok {
		return Frag{}, "" // remote images are not fetched
	}
	k, err := imageKey(path)
	if err != nil {
		return Frag{}, fmt.Sprintf("image %s: %v", filepath.Base(path), err)
	}
	d := p.mer.Async.get(k, false, func() (image.Image, error) { return decodeImage(path) })
	if d == nil {
		return Frag{}, "loading image…"
	}
	if d.err != nil {
		return Frag{}, fmt.Sprintf("image %s: %v", filepath.Base(path), d.err)
	}
	cw, ch, bg := p.cw, p.ch, p.bg
	dw, dh, cols, rows := fit(d.img.Bounds(), 1, w, cw, ch)
	key := fmt.Sprint("p", w, cw, ch, hex(bg), k)
	im := p.image(key, func() *image.RGBA { return scaled(d.img, dw, dh, cols*cw, rows*ch, bg) })
	return Frag{lines: make([]Line, rows), images: []Placed{{rows: rows, cols: cols, img: im}}}, ""
}

// relayout rebuilds the document, keeping the same content at the top.
func (p *Pager) relayout(b *bytes.Buffer) {
	src, delta := 0, 0
	if p.top < len(p.doc.lines) {
		src = p.doc.lines[p.top].src
		for i := p.top; i > 0 && p.doc.lines[i-1].src == src; i-- {
			delta++
		}
	}
	l := Layouter{src: p.src}
	if p.graphics() {
		l.heading, l.diagram, l.picture = p.headingFrag, p.diagramFrag, p.pictureFrag
	}
	p.doc = l.layout(max(p.cols-2*margin, 1))
	p.match = -1
	p.top = 0
	for i, ln := range p.doc.lines {
		if ln.src == src {
			p.top = i
			for p.top+1 < len(p.doc.lines) && delta > 0 && p.doc.lines[p.top+1].src == src {
				p.top++
				delta--
			}
			break
		}
	}
	p.clamp()

	used := map[*Img]bool{}
	for _, pl := range p.doc.images {
		used[pl.img] = true
	}
	for k, im := range p.imgs {
		if used[im] {
			continue
		}
		if im.sent {
			fmt.Fprintf(b, "\x1b_Ga=d,d=I,q=2,i=%d\x1b\\", im.id)
			im.sent = false
			delete(p.placed, im.id)
		}
		if len(p.imgs) > 128 {
			delete(p.imgs, k)
		}
	}
}

func (p *Pager) body() int { return max(p.rows-1, 1) }

func (p *Pager) clamp() {
	p.top = max(0, min(p.top, len(p.doc.lines)-p.body()))
}

func (p *Pager) draw(b *bytes.Buffer) {
	// Upload before starting the synchronized frame, so it stays short.
	for _, pl := range p.doc.images {
		if p.visible(pl) && !pl.img.sent {
			pl.img.transmit(b)
		}
	}
	b.WriteString("\x1b[?2026h\x1b[?25l")
	for y := range p.body() {
		fmt.Fprintf(b, "\x1b[%d;1H\x1b[0m\x1b[K", y+1)
		i := p.top + y
		if i >= len(p.doc.lines) {
			continue
		}
		if i == p.match {
			b.WriteString("\x1b[7m▶\x1b[0m ")
		} else {
			b.WriteString(strings.Repeat(" ", margin))
		}
		p.writeLine(b, p.doc.lines[i], p.cols-margin)
	}
	now := map[int]bool{}
	for _, pl := range p.doc.images {
		if !p.visible(pl) {
			continue
		}
		skip := max(p.top-pl.line, 0)
		row := max(pl.line-p.top, 0)
		n := min(pl.rows-skip, p.body()-row)
		cols := min(pl.cols, p.cols-margin-pl.col)
		if n <= 0 || cols <= 0 {
			continue
		}
		// Images are exactly whole cells, so cropping is in whole cells too.
		fmt.Fprintf(b, "\x1b[%d;%dH\x1b_Ga=p,q=2,C=1,i=%d,p=1,x=0,y=%d,w=%d,h=%d,c=%d,r=%d\x1b\\",
			row+1, margin+pl.col+1, pl.img.id, skip*p.ch, cols*p.cw, n*p.ch, cols, n)
		now[pl.img.id] = true
	}
	for id := range p.placed {
		if !now[id] {
			fmt.Fprintf(b, "\x1b_Ga=d,d=i,q=2,i=%d,p=1\x1b\\", id)
		}
	}
	p.placed = now
	p.status(b)
	b.WriteString("\x1b[?2026l")
}

func (p *Pager) visible(pl Placed) bool {
	return pl.line < p.top+p.body() && pl.line+pl.rows > p.top
}

func (p *Pager) status(b *bytes.Buffer) {
	s := fmt.Sprintf(" %s  %d/%d  q quit  / search  r reload", p.path,
		min(p.top+p.body(), len(p.doc.lines)), len(p.doc.lines))
	if p.message != "" {
		s = " " + p.message
	}
	if p.typing {
		s = "/" + p.query
	}
	cs := cells(s, Style{})
	for width(cs) > p.cols {
		cs = cs[:len(cs)-1]
	}
	fmt.Fprintf(b, "\x1b[%d;1H\x1b[0;7m%s%s\x1b[0m", p.rows, Line{cells: cs}.plain(),
		strings.Repeat(" ", p.cols-width(cs)))
}

func (p *Pager) writeLine(b *bytes.Buffer, ln Line, w int) {
	var cur Style
	used := 0
	for _, c := range ln.cells {
		if used+c.w > w {
			break
		}
		if c.st != cur {
			p.sgr(b, cur, c.st)
			cur = c.st
		}
		b.WriteString(c.s)
		used += c.w
	}
	if n := min(ln.fillW, w) - used; ln.fill && n > 0 {
		p.sgr(b, cur, Style{code: true})
		cur = Style{code: true}
		b.WriteString(strings.Repeat(" ", n))
	}
	p.sgr(b, cur, Style{})
}

func (p *Pager) sgr(b *bytes.Buffer, from, to Style) {
	if from.link != to.link {
		fmt.Fprintf(b, "\x1b]8;;%s\x1b\\", to.link)
	}
	b.WriteString("\x1b[0")
	for _, a := range []struct {
		on   bool
		code string
	}{{to.bold, ";1"}, {to.dim, ";2"}, {to.italic, ";3"}, {to.under, ";4"},
		{to.strike, ";9"}, {to.accent, ";36"}} {
		if a.on {
			b.WriteString(a.code)
		}
	}
	if to.code {
		if p.bgOK {
			mix := func(x uint8) int {
				if dark(p.bg) {
					return int(x) + (255-int(x))*10/100
				}
				return int(x) * 93 / 100
			}
			fmt.Fprintf(b, ";48;2;%d;%d;%d", mix(p.bg.R), mix(p.bg.G), mix(p.bg.B))
		} else {
			b.WriteString(";33")
		}
	}
	b.WriteString("m")
}

func (p *Pager) search(dir int) {
	n := len(p.doc.lines)
	if p.query == "" || n == 0 {
		return
	}
	start := p.match
	if start < 0 {
		start = p.top - dir
		if dir < 0 {
			start = p.top
		}
	}
	q := strings.ToLower(p.query)
	for k := 1; k <= n; k++ {
		i := ((start+dir*k)%n + n) % n
		if strings.Contains(strings.ToLower(p.doc.lines[i].plain()), q) {
			p.match = i
			if i < p.top || i >= p.top+p.body() {
				p.top = i - p.body()/3
				p.clamp()
			}
			return
		}
	}
	p.match = -1
	p.message = "not found: " + p.query
}

// key handles a key press and reports whether to quit.
func (p *Pager) key(k string, b *bytes.Buffer) bool {
	p.message = ""
	if p.typing {
		switch k {
		case "enter":
			p.typing = false
			p.match = -1
			p.search(1)
		case "esc", "ctrl-c":
			p.typing = false
		case "backspace":
			if r := []rune(p.query); len(r) > 0 {
				p.query = string(r[:len(r)-1])
			}
		default:
			if len([]rune(k)) == 1 {
				p.query += k
			}
		}
		return false
	}
	switch k {
	case "q", "ctrl-c":
		return true
	case "j", "down", "enter":
		p.top++
	case "k", "up":
		p.top--
	case " ", "pgdn", "f":
		p.top += max(p.body()-2, 1)
	case "b", "pgup":
		p.top -= max(p.body()-2, 1)
	case "d":
		p.top += p.body() / 2
	case "u":
		p.top -= p.body() / 2
	case "g", "home":
		p.top = 0
	case "G", "end":
		p.top = len(p.doc.lines)
	case "/":
		p.typing, p.query = true, ""
	case "n":
		p.search(1)
	case "N":
		p.search(-1)
	case "r":
		if src, err := p.load(); err != nil {
			p.message = err.Error()
		} else {
			p.src = src
			p.mer.forget()
			p.relayout(b)
		}
	}
	p.clamp()
	return false
}

func (p *Pager) run() error {
	// Register before entering the alternate screen so cleanup always runs.
	sig := make(chan os.Signal, 4)
	signal.Notify(sig, syscall.SIGWINCH, syscall.SIGTERM, syscall.SIGHUP, syscall.SIGINT)
	defer signal.Stop(sig)

	p.imgs, p.placed, p.match = map[string]*Img{}, map[int]bool{}, -1
	if err := p.t.write([]byte("\x1b[?1049h\x1b[?1007h\x1b[2J")); err != nil {
		return err
	}
	defer func() {
		var b bytes.Buffer
		for _, im := range p.imgs {
			if im.sent {
				fmt.Fprintf(&b, "\x1b_Ga=d,d=I,q=2,i=%d\x1b\\", im.id)
			}
		}
		b.WriteString("\x1b[0m\x1b[?2026l\x1b[?25h\x1b[?1007l\x1b[?1049l")
		p.t.write(b.Bytes())
	}()

	events := make(chan Event, 64)
	stop := make(chan struct{})
	finished := make(chan struct{})
	go func() {
		defer close(finished)
		defer close(events)
		var d Decoder
		buf := make([]byte, 4096)
		for {
			n, err := p.t.read(buf)
			if err != nil {
				return
			}
			for _, ev := range d.feed(buf[:n]) {
				select {
				case events <- ev:
				case <-stop:
					return
				}
			}
			select {
			case <-stop:
				return
			default:
			}
		}
	}()
	defer func() { close(stop); <-finished }() // before the terminal is restored

	// The 1x1 query image is never stored; DA1 marks the end of the replies.
	p.t.write([]byte(colorQuery + "\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\\x1b[c"))
	var early []Event
	deadline := time.After(2 * time.Second)
probe:
	for {
		select {
		case ev, ok := <-events:
			if !ok {
				return fmt.Errorf("terminal closed")
			}
			if da1Re.MatchString(ev.reply) {
				break probe
			}
			if ev.key != "" {
				early = append(early, ev)
			}
			p.reply(ev.reply)
		case <-deadline:
			break probe
		}
	}

	p.measure()
	var b bytes.Buffer
	p.relayout(&b)
	for _, ev := range early {
		if p.key(ev.key, &b) {
			return nil
		}
	}
	redraw := true
	var settle, recheck <-chan time.Time
	poll := time.NewTicker(2 * time.Second)
	defer poll.Stop()
	for {
		// Drain pending input first so held keys do not queue up frames.
		if redraw && len(events) == 0 {
			p.draw(&b)
			redraw = false
		}
		if b.Len() > 0 {
			if err := p.t.write(b.Bytes()); err != nil {
				return err
			}
			b.Reset()
		}
		resized := false
		select {
		case ev, ok := <-events:
			if !ok {
				return nil
			}
			if ev.key != "" {
				if p.key(ev.key, &b) {
					return nil
				}
				redraw = true
				break
			}
			before := [...]any{p.fg, p.bg, p.fgOK, p.bgOK, p.replyW, p.replyH, p.kitty}
			p.reply(ev.reply)
			if before != [...]any{p.fg, p.bg, p.fgOK, p.bgOK, p.replyW, p.replyH, p.kitty} {
				p.measure()
				p.relayout(&b)
				redraw = true
			}
		case <-p.mer.done:
			p.relayout(&b)
			redraw = true
		case s := <-sig:
			if s != syscall.SIGWINCH {
				return nil
			}
			settle = time.After(70 * time.Millisecond)
		case <-settle:
			settle, recheck = nil, time.After(250*time.Millisecond)
			// A tab created in the background may only now have real colours.
			b.WriteString(colorQuery)
			resized = p.measure()
		case <-recheck:
			recheck = nil
			resized = p.measure()
		case <-poll.C:
			resized = p.measure()
		}
		if resized {
			p.relayout(&b)
			b.WriteString("\x1b[2J")
			p.placed = map[int]bool{} // 2J also removes placements
			redraw = true
		}
	}
}

func dump(f Frag) string {
	var out []string
	for _, ln := range f.lines {
		out = append(out, strings.TrimRight(ln.plain(), " "))
	}
	return strings.Join(slices.Clip(out), "\n") + "\n"
}
