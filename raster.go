package main

import (
	"bytes"
	"compress/zlib"
	"encoding/base64"
	"fmt"
	"image"
	"image/color"
	"image/draw"
	"strings"

	"github.com/rivo/uniseg"
	xdraw "golang.org/x/image/draw"
	"golang.org/x/image/font"
	"golang.org/x/image/font/gofont/gobold"
	"golang.org/x/image/font/opentype"
	"golang.org/x/image/font/sfnt"
	"golang.org/x/image/math/fixed"
)

// Img is rasterized on first use, at exactly rows*cols cells.
type Img struct {
	id     int
	sent   bool
	render func() *image.RGBA
}

// transmit encodes the image as a chunked kitty graphics upload. RGBA+zlib is
// used because that is what kitty_probe.py verified.
func (im *Img) transmit(b *bytes.Buffer) {
	px := im.render()
	var z bytes.Buffer
	zw, _ := zlib.NewWriterLevel(&z, zlib.BestSpeed)
	zw.Write(px.Pix)
	zw.Close()
	data := base64.StdEncoding.EncodeToString(z.Bytes())
	for first := true; first || data != ""; first = false {
		n := min(len(data), 4096)
		more := 0
		if n < len(data) {
			more = 1
		}
		if first {
			fmt.Fprintf(b, "\x1b_Ga=t,q=2,f=32,o=z,i=%d,s=%d,v=%d,m=%d;", im.id, px.Rect.Dx(), px.Rect.Dy(), more)
		} else {
			fmt.Fprintf(b, "\x1b_Gq=2,m=%d;", more)
		}
		b.WriteString(data[:n])
		b.WriteString("\x1b\\")
		data = data[n:]
	}
	im.sent = true
}

type Heads struct{ font *sfnt.Font }

func newHeads(data []byte) (*Heads, error) {
	if data == nil {
		data = gobold.TTF
	}
	c, err := opentype.ParseCollection(data) // also accepts single fonts
	if err != nil {
		return nil, err
	}
	f, err := c.Font(0)
	return &Heads{f}, err
}

func (h *Heads) covers(s string) bool {
	var buf sfnt.Buffer
	for _, r := range s {
		if g, err := h.font.GlyphIndex(&buf, r); err != nil || g == 0 {
			return false
		}
	}
	return true
}

func headRows(level int) int {
	if level == 1 {
		return 3
	}
	return 2
}

type headLayout struct {
	lines            []string
	rows, cols, size int
}

// plan wraps a heading by pixel width. It fails when the image could not cover
// the real text underneath, or when text would be a better choice.
func (h *Heads) plan(s string, level, w, cw, ch int) (headLayout, bool) {
	s = strings.Join(strings.Fields(s), " ")
	if s == "" || w < 20 || cw < 1 || ch < 1 || !h.covers(s) {
		return headLayout{}, false
	}
	rows := headRows(level)
	size := rows * ch * 68 / 100
	face, err := h.face(size)
	if err != nil {
		return headLayout{}, false
	}
	defer face.Close()
	px := func(s string) int { return font.MeasureString(face, s).Ceil() + cw/2 }
	var lines []string
	cur := ""
	for _, word := range strings.Split(s, " ") {
		try := word
		if cur != "" {
			try = cur + " " + word
		}
		if px(try) <= w*cw {
			cur = try
			continue
		}
		if cur != "" {
			lines = append(lines, cur)
		}
		cur = ""
		g := uniseg.NewGraphemes(word)
		for g.Next() {
			if cur != "" && px(cur+g.Str()) > w*cw {
				lines = append(lines, cur)
				cur = ""
			}
			cur += g.Str()
		}
	}
	lines = append(lines, cur)
	cols := 0
	for _, ln := range lines {
		cols = max(cols, (px(ln)+cw-1)/cw, uniseg.StringWidth(ln))
	}
	if cols > w || len(lines) > 8 {
		return headLayout{}, false
	}
	return headLayout{lines, rows, cols, size}, true
}

func (h *Heads) face(size int) (font.Face, error) {
	return opentype.NewFace(h.font, &opentype.FaceOptions{Size: float64(size), DPI: 72, Hinting: font.HintingNone})
}

func (h *Heads) draw(p headLayout, cw, ch int, fg, bg color.RGBA) *image.RGBA {
	im := solid(p.cols*cw, p.rows*ch*len(p.lines), bg)
	face, err := h.face(p.size)
	if err != nil {
		return im
	}
	defer face.Close()
	m := face.Metrics()
	for i, ln := range p.lines {
		pad := (fixed.I(p.rows*ch) - m.Ascent - m.Descent) / 2
		d := font.Drawer{Dst: im, Src: image.NewUniform(fg), Face: face,
			Dot: fixed.Point26_6{Y: fixed.I(i*p.rows*ch) + pad + m.Ascent}}
		d.DrawString(ln)
	}
	return im
}

func solid(w, h int, c color.RGBA) *image.RGBA {
	im := image.NewRGBA(image.Rect(0, 0, w, h))
	draw.Draw(im, im.Rect, image.NewUniform(c), image.Point{}, draw.Src)
	return im
}

const (
	mermaidScale = 3  // device scale passed to mmdc
	cssPerRow    = 22 // CSS pixels of diagram shown per terminal row
	maxPixels    = 8000
)

// fit returns the drawn pixel size and cell box for an image with scale
// pixels per CSS pixel. It shows CSS pixels at the size a browser would next
// to text of the terminal's size, but never wider than w columns.
func fit(src image.Rectangle, scale float64, w, cw, ch int) (dw, dh, cols, rows int) {
	k := float64(ch) / cssPerRow / scale
	k = min(k, float64(w*cw)/float64(src.Dx()), maxPixels/float64(src.Dy()))
	dw = max(int(float64(src.Dx())*k), 1)
	dh = max(int(float64(src.Dy())*k), 1)
	return dw, dh, (dw + cw - 1) / cw, (dh + ch - 1) / ch
}

func scaled(src image.Image, dw, dh, w, h int, bg color.RGBA) *image.RGBA {
	im := solid(w, h, bg)
	xdraw.CatmullRom.Scale(im, image.Rect(0, 0, dw, dh), src, src.Bounds(), xdraw.Over, nil)
	return im
}
