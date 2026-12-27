// Package assets holds what the CLI binary embeds: the WASI engine, the static web UI and sim data.
// `make cli-wasm`, `make cli-web` and `make cli-sims` fill dist/; a missing piece names its make target.
package assets

import (
	"embed"
	"errors"
	"fmt"
	"io/fs"
)

// "all:" keeps Next's _next/ directory, which the default rules would skip.
//
//go:embed all:dist
var embedded embed.FS

func dist() fs.FS {
	d, err := fs.Sub(embedded, "dist")
	if err != nil {
		panic(err) // "dist" is embedded above
	}
	return d
}

// EngineWasm returns the WASI engine.
func EngineWasm() ([]byte, error) { return engineWasm(dist()) }

// Web returns the static web UI.
func Web() (fs.FS, error) { return web(dist()) }

// Sim returns the data of one sim, for example presets/ and scenarios/ for "flashsale".
func Sim(name string) (fs.FS, error) { return sim(dist(), name) }

func engineWasm(d fs.FS) ([]byte, error) {
	b, err := fs.ReadFile(d, "engine.wasm")
	if err != nil {
		return nil, notBuilt(err, "engine.wasm is not built: run `make cli-wasm`")
	}
	return b, nil
}

func web(d fs.FS) (fs.FS, error) {
	return subdir(d, "web", "web UI is not built: run `make cli-web`")
}

func sim(d fs.FS, name string) (fs.FS, error) {
	if !fs.ValidPath(name) || name == "." || name == "engine.wasm" || name == "web" {
		return nil, fmt.Errorf("invalid sim name %q", name)
	}
	return subdir(d, name, "sim data for "+name+" is not built: run `make cli-sims`")
}

func subdir(d fs.FS, dir, msg string) (fs.FS, error) {
	if fi, err := fs.Stat(d, dir); err != nil {
		return nil, notBuilt(err, msg)
	} else if !fi.IsDir() {
		return nil, errors.New(msg)
	}
	return fs.Sub(d, dir)
}

// notBuilt turns "does not exist" into the make-target hint and keeps any other error as it is.
func notBuilt(err error, msg string) error {
	if errors.Is(err, fs.ErrNotExist) {
		return errors.New(msg)
	}
	return err
}
