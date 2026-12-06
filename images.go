package main

import (
	"errors"
	"fmt"
	"image"
	_ "image/gif"
	_ "image/jpeg"
	_ "image/png"
	"io/fs"
	"net/url"
	"os"
	"path/filepath"
	"strings"

	_ "golang.org/x/image/bmp"
	_ "golang.org/x/image/tiff"
	_ "golang.org/x/image/webp"
)

const maxImageBytes = 64 << 20

// localImage resolves a Markdown image destination to a file, relative to
// dir. It reports ok=false for URLs, which are not fetched.
func localImage(dest, dir string) (path string, ok bool) {
	dest = strings.TrimSpace(dest)
	if u, err := url.Parse(dest); err == nil && u.Scheme != "" {
		if u.Scheme != "file" || u.Host != "" && u.Host != "localhost" {
			return "", false
		}
		dest = u.Path
	} else if strings.HasPrefix(dest, "//") || dest == "" {
		return "", false
	}
	if !filepath.IsAbs(dest) {
		dest = filepath.Join(dir, dest)
	}
	// Markdown destinations are often percent-encoded, as in my%20image.png.
	if _, err := os.Stat(dest); err != nil {
		if d, err := url.PathUnescape(dest); err == nil {
			return d, true
		}
	}
	return dest, true
}

// imageKey changes when the file does, so reloading picks up edits.
func imageKey(path string) (string, error) {
	st, err := os.Stat(path)
	if errors.Is(err, fs.ErrNotExist) {
		return "", errors.New("not found")
	}
	if err != nil {
		return "", err
	}
	if !st.Mode().IsRegular() {
		return "", errors.New("not a regular file")
	}
	if st.Size() > maxImageBytes {
		return "", fmt.Errorf("larger than %d MB", maxImageBytes>>20)
	}
	return fmt.Sprint("img\n", path, "\n", st.Size(), "\n", st.ModTime().UnixNano()), nil
}

func decodeImage(path string) (image.Image, error) {
	f, err := os.Open(path)
	if err != nil {
		return nil, err
	}
	defer f.Close()
	cfg, format, err := image.DecodeConfig(f)
	if err != nil {
		if strings.EqualFold(filepath.Ext(path), ".svg") {
			return nil, errors.New("SVG is not supported")
		}
		return nil, err
	}
	if cfg.Width < 1 || cfg.Height < 1 || cfg.Width*cfg.Height > 100_000_000 {
		return nil, fmt.Errorf("unsupported size %dx%d", cfg.Width, cfg.Height)
	}
	if _, err := f.Seek(0, 0); err != nil {
		return nil, err
	}
	img, got, err := image.Decode(f)
	if err == nil && got != format {
		err = errors.New("format changed while reading")
	}
	return img, err
}
