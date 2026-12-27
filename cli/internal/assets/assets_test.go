package assets

import (
	"strings"
	"testing"
	"testing/fstest"
)

func TestMissingAssetsNameTheMakeTarget(t *testing.T) {
	empty := fstest.MapFS{}
	_, errWasm := engineWasm(empty)
	_, errWeb := web(empty)
	_, errSim := sim(empty, "flashsale")
	for _, c := range []struct {
		err  error
		want string
	}{
		{errWasm, "make cli-wasm"},
		{errWeb, "make cli-web"},
		{errSim, "make cli-sims"},
	} {
		if c.err == nil || !strings.Contains(c.err.Error(), c.want) {
			t.Errorf("err = %v, want it to contain %q", c.err, c.want)
		}
	}
}

func TestBuiltAssetsAreServed(t *testing.T) {
	d := fstest.MapFS{
		"engine.wasm":                 {Data: []byte("\x00asm")},
		"web/index.html":              {Data: []byte("<html>")},
		"flashsale/presets/01-a.json": {Data: []byte("{}")},
	}
	if b, err := engineWasm(d); err != nil || string(b) != "\x00asm" {
		t.Errorf("engineWasm = %q, %v", b, err)
	}
	w, err := web(d)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := w.Open("index.html"); err != nil {
		t.Error(err)
	}
	s, err := sim(d, "flashsale")
	if err != nil {
		t.Fatal(err)
	}
	if _, err := s.Open("presets/01-a.json"); err != nil {
		t.Error(err)
	}
	if _, err := sim(d, "../web"); err == nil {
		t.Error("sim accepted a path outside its name space")
	}
}

func TestEmbeddedRootIsReadable(t *testing.T) {
	// dist/README.md is always embedded, so the embedded tree has a dist root even when nothing is built.
	if _, err := EngineWasm(); err != nil && !strings.Contains(err.Error(), "make cli-wasm") {
		t.Errorf("unexpected error %v", err)
	}
}
