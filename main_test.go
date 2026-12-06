package main

import (
	"bytes"
	"context"
	"image"
	"image/color"
	"image/png"
	"os"
	"reflect"
	"strings"
	"testing"

	"github.com/rivo/uniseg"
)

func TestNoEscapeInjection(t *testing.T) {
	src := "# a\x1b]0;x\x07\n\n`\x1b[2J` [l](http://x/\x1b) \u009b31m\n\n```\n\x1b_Gx\x1b\\\n```\n"
	l := Layouter{src: []byte(src)}
	for _, r := range dump(l.layout(40)) {
		if r != '\n' && (r < 0x20 || r >= 0x7f && r < 0xa0) {
			t.Fatalf("control %U leaked", r)
		}
	}
}

func TestWidthNeverExceeded(t *testing.T) {
	src, err := os.ReadFile("sample.md")
	if err != nil {
		t.Fatal(err)
	}
	for _, w := range []int{30, 40, 80, 145} {
		l := Layouter{src: src}
		for _, ln := range l.layout(w).lines {
			if n := width(ln.cells); n > w {
				t.Errorf("w=%d: %d wide: %q", w, n, ln.plain())
			}
		}
	}
}

func TestHeadingCoversText(t *testing.T) {
	h, err := newHeads(nil)
	if err != nil {
		t.Fatal(err)
	}
	for _, cell := range [][2]int{{20, 45}, {23, 50}, {41, 90}, {8, 16}} {
		for _, w := range []int{20, 31, 145} {
			for level := 1; level <= 2; level++ {
				p, ok := h.plan("illicit lilt: a fairly long heading, Überschrift Заголовок", level, w, cell[0], cell[1])
				if !ok {
					continue
				}
				if p.cols > w {
					t.Errorf("%v w=%d: %d cols", cell, w, p.cols)
				}
				for _, ln := range p.lines {
					if uniseg.StringWidth(ln) > p.cols {
						t.Errorf("text wider than image: %q", ln)
					}
				}
				im := h.draw(p, cell[0], cell[1], color.RGBA{255, 255, 255, 255}, color.RGBA{0, 0, 0, 255})
				if im.Rect.Dx() != p.cols*cell[0] || im.Rect.Dy() != p.rows*len(p.lines)*cell[1] || !im.Opaque() {
					t.Errorf("bad image %v for %+v", im.Rect, p)
				}
			}
		}
	}
	if _, ok := h.plan("日本語", 1, 80, 20, 45); ok {
		t.Error("uncovered glyphs must fall back to text")
	}
}

func TestDecoder(t *testing.T) {
	var d Decoder
	var got []Event
	for _, s := range []string{"j\x1b[", "A\x1b]11;rgb:1616/1111/2121\x1b", "\\é\x1b[?62c", "\x1b", ""} {
		got = append(got, d.feed([]byte(s))...)
	}
	want := []Event{{key: "j"}, {key: "up"}, {reply: "]11;rgb:1616/1111/2121"}, {key: "é"}, {reply: "[?62c"}, {key: "esc"}}
	if !reflect.DeepEqual(got, want) {
		t.Errorf("%+v", got)
	}
	if _, c, ok := parseColor(want[2].reply); !ok || c != (color.RGBA{0x16, 0x11, 0x21, 255}) {
		t.Error(c, ok)
	}
}

func TestDrawCropsImages(t *testing.T) {
	im := &Img{id: 7, render: func() *image.RGBA { return solid(40, 160, color.RGBA{A: 255}) }}
	p := &Pager{rows: 5, cols: 30, cw: 20, ch: 45, top: 3, imgs: map[string]*Img{}, placed: map[int]bool{}, match: -1,
		doc: Frag{lines: make([]Line, 20), images: []Placed{{line: 1, rows: 10, cols: 2, img: im}}}}
	var b bytes.Buffer
	p.draw(&b)
	if !strings.Contains(b.String(), "\x1b[1;3H\x1b_Ga=p,q=2,C=1,i=7,p=1,x=0,y=90,w=40,h=180,c=2,r=4") {
		t.Errorf("%q", b.String())
	}
	p.top = 12
	b.Reset()
	p.draw(&b)
	if !strings.Contains(b.String(), "a=d,d=i,q=2,i=7") {
		t.Error("offscreen image not removed")
	}
}

func TestMermaid(t *testing.T) {
	bin := os.Getenv("MMDC")
	if bin == "" {
		t.Skip("set MMDC to run")
	}
	ctx := context.Background()
	m := newMermaid(newAsync(ctx), bin)
	th := Theme{name: "term", fg: color.RGBA{0xd4, 0xcb, 0xe5, 255}, bg: color.RGBA{0x16, 0x11, 0x21, 255}, fgOK: true}
	img, err := m.run("graph LR\n A[Start] --> B{Ok?} -->|yes| C[Done]\n", th)
	if err != nil {
		t.Fatal(err)
	}
	dw, dh, cols, rows := fit(img.Bounds(), mermaidScale, 60, 20, 45)
	if cols > 60 || dw > cols*20 || dh > rows*45 {
		t.Error(dw, dh, cols, rows)
	}
	t.Log(img.Bounds(), dw, dh, cols, rows)
	if out := os.Getenv("MERMAID_OUT"); out != "" {
		f, _ := os.Create(out)
		png.Encode(f, img)
		f.Close()
	}
	if _, err := m.run("graph LR\n A[[[ -->", th); err == nil {
		t.Error("expected a syntax error")
	} else {
		t.Log(err)
	}
}

func TestTheme(t *testing.T) {
	fg, bg := color.RGBA{0xd4, 0xcb, 0xe5, 255}, color.RGBA{0x16, 0x11, 0x21, 255}
	for _, c := range []struct {
		t    Theme
		want string
		cfg  bool
	}{
		{Theme{"term", fg, bg, true}, "base", true},
		{Theme{"term", fg, bg, false}, "dark", false},
		{Theme{"auto", fg, color.RGBA{250, 250, 250, 255}, true}, "default", false},
		{Theme{"forest", fg, bg, true}, "forest", false},
	} {
		name, cfg := c.t.resolved()
		if name != c.want || (cfg != nil) != c.cfg {
			t.Errorf("%+v: %s %s", c.t, name, cfg)
		}
	}
	a, b := Theme{"forest", fg, bg, true}, Theme{"forest", bg, bg, true}
	if a.key() != b.key() {
		t.Error("text colour must not affect non-term themes")
	}
	for _, s := range []string{"-c", "Dark", "../x", ""} {
		if validTheme(s) == nil {
			t.Errorf("accepted %q", s)
		}
	}
	if mix(bg, fg, 50) != "#756e83" {
		t.Error(mix(bg, fg, 50))
	}
}

func TestStandalone(t *testing.T) {
	for md, want := range map[string]bool{
		"![a](x.png)":                true,
		"  ![a](x.png)  ":            true,
		"[![a](x.png)](https://e.x)": true,
		"see ![a](x.png)":            false,
		"![a](x.png) ![b](y.png)":    false,
		"![a](x.png)\ntext":          false,
	} {
		var got []string
		l := Layouter{src: []byte(md), picture: func(dest string, w int) (Frag, string) {
			got = append(got, dest)
			return Frag{lines: make([]Line, 2)}, ""
		}}
		l.layout(40)
		if (len(got) == 1) != want {
			t.Errorf("%q: %v", md, got)
		}
	}
}

func TestLocalImage(t *testing.T) {
	dir := t.TempDir()
	os.WriteFile(dir+"/my image.png", nil, 0o600)
	for dest, want := range map[string]string{
		"a/b.png":                    dir + "/a/b.png",
		"/abs/c.png":                 "/abs/c.png",
		"my%20image.png":             dir + "/my image.png",
		"file:///abs/d.png":          "/abs/d.png",
		"https://example.com/x.png":  "",
		"//example.com/x.png":        "",
		"data:image/png;base64,AAAA": "",
		"file://host/x.png":          "",
	} {
		got, ok := localImage(dest, dir)
		if !ok {
			got = ""
		}
		if got != want {
			t.Errorf("%q: got %q, want %q", dest, got, want)
		}
	}
	if _, err := imageKey(dir); err == nil {
		t.Error("directories must be refused")
	}
	if _, err := imageKey("/dev/zero"); err == nil {
		t.Error("devices must be refused")
	}
}

func TestDecodeImage(t *testing.T) {
	dir := t.TempDir()
	src := image.NewNRGBA(image.Rect(0, 0, 300, 100))
	f, _ := os.Create(dir + "/a.png")
	png.Encode(f, src)
	f.Close()
	img, err := decodeImage(dir + "/a.png")
	if err != nil || img.Bounds().Dx() != 300 {
		t.Fatal(img, err)
	}
	os.WriteFile(dir+"/b.svg", []byte("<svg/>"), 0o600)
	if _, err := decodeImage(dir + "/b.svg"); err == nil || !strings.Contains(err.Error(), "SVG") {
		t.Error(err)
	}
	// 300x100 CSS px at 45 px rows: about 2x, within 80 columns of 20 px.
	_, _, cols, rows := fit(img.Bounds(), 1, 80, 20, 45)
	if cols != 31 || rows != 5 {
		t.Error(cols, rows)
	}
}
