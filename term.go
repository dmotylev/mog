package main

import (
	"fmt"
	"image/color"
	"regexp"
	"strconv"
	"strings"
	"unicode/utf8"

	"golang.org/x/sys/unix"
	"golang.org/x/term"
)

type Term struct {
	fd  int
	old *term.State
}

func openTerm() (*Term, error) {
	fd, err := unix.Open("/dev/tty", unix.O_RDWR|unix.O_CLOEXEC, 0)
	if err != nil {
		return nil, fmt.Errorf("no terminal: %w", err)
	}
	old, err := term.MakeRaw(fd)
	if err != nil {
		unix.Close(fd)
		return nil, err
	}
	t := &Term{fd, old}
	// Reads return empty after 100 ms, which also disambiguates a bare Escape.
	tio, err := unix.IoctlGetTermios(fd, getTermios)
	if err == nil {
		tio.Cc[unix.VMIN], tio.Cc[unix.VTIME] = 0, 1
		err = unix.IoctlSetTermios(fd, setTermios, tio)
	}
	if err != nil {
		t.close()
		return nil, err
	}
	return t, nil
}

func (t *Term) close() { term.Restore(t.fd, t.old) }

func (t *Term) read(b []byte) (int, error) {
	for {
		n, err := unix.Read(t.fd, b)
		if err != unix.EINTR {
			return n, err
		}
	}
}

func (t *Term) write(b []byte) error {
	for len(b) > 0 {
		n, err := unix.Write(t.fd, b)
		if err == unix.EINTR || err == unix.EAGAIN {
			continue
		}
		if err != nil {
			return err
		}
		b = b[n:]
	}
	return nil
}

func (t *Term) size() (unix.Winsize, error) {
	ws, err := unix.IoctlGetWinsize(t.fd, unix.TIOCGWINSZ)
	if err != nil {
		return unix.Winsize{}, err
	}
	return *ws, nil
}

// Event is a key name, typed text, or a terminal reply.
type Event struct {
	key   string // "up", "esc", "enter", or the typed character
	reply string // raw body of CSI/OSC/APC replies, with their introducer
}

// Decoder splits terminal input into events, keeping incomplete sequences.
type Decoder struct{ buf []byte }

var csiKeys = map[string]string{
	"[A": "up", "[B": "down", "[H": "home", "[F": "end", "[5~": "pgup", "[6~": "pgdn",
	"[1~": "home", "[4~": "end", "[7~": "home", "[8~": "end",
	"OA": "up", "OB": "down", "OH": "home", "OF": "end",
}

// feed consumes input. Empty input means a read timed out, so a pending
// partial sequence is taken to be an Escape press.
func (d *Decoder) feed(in []byte) []Event {
	d.buf = append(d.buf, in...)
	var out []Event
	for len(d.buf) > 0 {
		ev, n := decode(d.buf)
		if n == 0 {
			if len(in) > 0 || len(d.buf) > 1 && strings.ContainsRune("]_PX^", rune(d.buf[1])) && len(d.buf) < 4096 {
				break
			}
			ev, n = Event{}, len(d.buf)
			if n == 1 {
				ev.key = "esc"
			}
		}
		d.buf = d.buf[n:]
		if ev != (Event{}) {
			out = append(out, ev)
		}
	}
	return out
}

// decode returns the first event and its length, or 0 if b is incomplete.
func decode(b []byte) (Event, int) {
	if b[0] != 0x1b {
		switch b[0] {
		case '\r', '\n':
			return Event{key: "enter"}, 1
		case 0x7f, 8:
			return Event{key: "backspace"}, 1
		case 3:
			return Event{key: "ctrl-c"}, 1
		case ' ':
			return Event{key: " "}, 1
		}
		if b[0] < 0x20 {
			return Event{}, 1
		}
		if !utf8.FullRune(b) {
			return Event{}, 0
		}
		r, n := utf8.DecodeRune(b)
		return Event{key: string(r)}, n
	}
	if len(b) < 2 {
		return Event{}, 0
	}
	switch b[1] {
	case 0x1b:
		return Event{key: "esc"}, 1
	case '[':
		for i := 2; i < len(b); i++ {
			if b[i] >= 0x40 && b[i] <= 0x7e {
				s := string(b[1 : i+1])
				if k := csiKeys[s]; k != "" {
					return Event{key: k}, i + 1
				}
				return Event{reply: s}, i + 1
			}
		}
		return Event{}, 0
	case 'O':
		if len(b) < 3 {
			return Event{}, 0
		}
		return Event{key: csiKeys[string(b[1:3])]}, 3
	case ']', '_', 'P', 'X', '^':
		for i := 2; i < len(b); i++ {
			if b[i] == 7 {
				return Event{reply: string(b[1:i])}, i + 1
			}
			if b[i] == 0x1b && i+1 < len(b) && b[i+1] == '\\' {
				return Event{reply: string(b[1:i])}, i + 2
			}
		}
		return Event{}, 0
	}
	return Event{}, 2 // Alt+key
}

var (
	colorRe = regexp.MustCompile(`^\](1[01]);rgba?:([0-9a-fA-F]+)/([0-9a-fA-F]+)/([0-9a-fA-F]+)`)
	cellRe  = regexp.MustCompile(`^\[6;(\d+);(\d+)t$`)
	da1Re   = regexp.MustCompile(`^\[\?[0-9;]*c$`)
)

func parseColor(r string) (which string, c color.RGBA, ok bool) {
	m := colorRe.FindStringSubmatch(r)
	if m == nil {
		return
	}
	var v [3]uint8
	for i := range v {
		h := m[i+2]
		if len(h) > 4 {
			return
		}
		n, _ := strconv.ParseUint(h, 16, 32)
		v[i] = uint8(n * 255 / (1<<(4*len(h)) - 1))
	}
	return m[1], color.RGBA{v[0], v[1], v[2], 255}, true
}
