package main

import (
	"encoding/json"
	"fmt"
	"image/color"
	"regexp"
)

// Theme is the Mermaid look for one set of terminal colours.
//
//	term: Mermaid's base theme, coloured from the terminal's text and background
//	auto: Mermaid's dark or default theme, picked by background brightness
//	other names are passed to mmdc as they are
type Theme struct {
	name   string
	fg, bg color.RGBA
	fgOK   bool
}

var themeName = regexp.MustCompile(`^[a-z][a-z0-9-]*$`)

func validTheme(s string) error {
	if !themeName.MatchString(s) {
		return fmt.Errorf("bad theme %q", s)
	}
	return nil
}

// resolved returns the mmdc theme and, for term, Mermaid config JSON.
func (t Theme) resolved() (name string, config []byte) {
	switch {
	case t.name == "term" && t.fgOK:
		return "base", termConfig(t.fg, t.bg)
	case t.name == "term" || t.name == "auto":
		if dark(t.bg) {
			return "dark", nil
		}
		return "default", nil
	}
	return t.name, nil
}

// key identifies the rendered output, so it changes with the colours only
// when the theme uses them.
func (t Theme) key() string {
	name, cfg := t.resolved()
	return name + "\n" + hex(t.bg) + "\n" + string(cfg)
}

// mix returns a with p percent of b.
func mix(a, b color.RGBA, p int) string {
	m := func(x, y uint8) int { return (int(x)*(100-p) + int(y)*p + 50) / 100 }
	return fmt.Sprintf("#%02x%02x%02x", m(a.R, b.R), m(a.G, b.G), m(a.B, b.B))
}

func termConfig(fg, bg color.RGBA) []byte {
	v := map[string]any{
		"darkMode":   dark(bg),
		"background": hex(bg),
		"fontSize":   "16px",

		"primaryColor":       mix(bg, fg, 12),
		"primaryTextColor":   hex(fg),
		"primaryBorderColor": mix(bg, fg, 55),
		"secondaryColor":     mix(bg, fg, 20),
		"tertiaryColor":      mix(bg, fg, 6),
		"lineColor":          mix(bg, fg, 75),
		"textColor":          hex(fg),
		"titleColor":         hex(fg),

		"mainBkg":             mix(bg, fg, 12),
		"nodeBorder":          mix(bg, fg, 55),
		"nodeTextColor":       hex(fg),
		"edgeLabelBackground": hex(bg),
		"clusterBkg":          mix(bg, fg, 6),
		"clusterBorder":       mix(bg, fg, 35),
		"noteBkgColor":        mix(bg, fg, 20),
		"noteTextColor":       hex(fg),
		"noteBorderColor":     mix(bg, fg, 45),
	}
	b, _ := json.Marshal(map[string]any{"theme": "base", "themeVariables": v})
	return b
}
