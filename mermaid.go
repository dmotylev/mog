package main

import (
	"bytes"
	"context"
	"errors"
	"fmt"
	"image"
	"image/color"
	"image/png"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"syscall"
	"time"
)

// Mermaid renders diagrams in the background with mmdc.
type Mermaid struct {
	bin string
	*Async
}

func newMermaid(a *Async, bin string) *Mermaid { return &Mermaid{bin, a} }

func (m *Mermaid) key(src string, t Theme) string {
	return t.key() + "\n" + src
}

// get returns the diagram, or nil after starting it if it is not ready.
func (m *Mermaid) get(src string, t Theme) *diagram {
	return m.Async.get(m.key(src, t), true, func() (image.Image, error) { return m.run(src, t) })
}

func (m *Mermaid) run(src string, t Theme) (image.Image, error) {
	bin, err := exec.LookPath(m.bin)
	if err != nil {
		return nil, fmt.Errorf("mmdc not found; install @mermaid-js/mermaid-cli or pass -mmdc")
	}
	if bin, err = filepath.Abs(bin); err != nil { // cmd.Dir would break a relative path
		return nil, err
	}
	dir, err := os.MkdirTemp("", "mog-")
	if err != nil {
		return nil, err
	}
	defer os.RemoveAll(dir)
	in, out := filepath.Join(dir, "in.mmd"), filepath.Join(dir, "out.png")
	if err := os.WriteFile(in, []byte(src), 0o600); err != nil {
		return nil, err
	}
	theme, config := t.resolved()
	args := []string{"-q", "-i", in, "-o", out, "-t", theme, "-b", hex(t.bg), "-s", fmt.Sprint(mermaidScale)}
	if config != nil {
		path := filepath.Join(dir, "config.json")
		if err := os.WriteFile(path, config, 0o600); err != nil {
			return nil, err
		}
		args = append(args, "-c", path)
	}
	ctx, cancel := context.WithTimeout(m.ctx, 60*time.Second)
	defer cancel()
	cmd := exec.CommandContext(ctx, bin, args...)
	cmd.Dir = dir
	cmd.Env = append(os.Environ(), browserEnv()...)
	// SIGTERM lets puppeteer close its browser, which has its own process group.
	cmd.SysProcAttr = &syscall.SysProcAttr{Setpgid: true}
	cmd.Cancel = func() error { return syscall.Kill(-cmd.Process.Pid, syscall.SIGTERM) }
	cmd.WaitDelay = 3 * time.Second
	var log bytes.Buffer
	cmd.Stdout, cmd.Stderr = &log, &log
	if err := cmd.Run(); err != nil {
		if ctx.Err() == context.DeadlineExceeded {
			return nil, errors.New("mmdc timed out")
		}
		for _, ln := range strings.Split(log.String(), "\n") {
			if ln = strings.TrimSpace(ln); ln != "" {
				return nil, errors.New(ln)
			}
		}
		return nil, err
	}
	data, err := os.ReadFile(out)
	if err != nil {
		return nil, err
	}
	cfg, err := png.DecodeConfig(bytes.NewReader(data))
	if err != nil {
		return nil, err
	}
	if cfg.Width*cfg.Height > 100_000_000 {
		return nil, fmt.Errorf("diagram too large: %dx%d", cfg.Width, cfg.Height)
	}
	return png.Decode(bytes.NewReader(data))
}

// browserEnv points puppeteer at an installed Chrome unless one is configured.
func browserEnv() []string {
	if os.Getenv("PUPPETEER_EXECUTABLE_PATH") != "" || runtime.GOOS != "darwin" {
		return nil
	}
	const chrome = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
	if _, err := os.Stat(chrome); err != nil {
		return nil
	}
	return []string{"PUPPETEER_EXECUTABLE_PATH=" + chrome}
}

func hex(c color.RGBA) string { return fmt.Sprintf("#%02x%02x%02x", c.R, c.G, c.B) }

func dark(c color.RGBA) bool {
	return 299*int(c.R)+587*int(c.G)+114*int(c.B) < 128*1000
}
