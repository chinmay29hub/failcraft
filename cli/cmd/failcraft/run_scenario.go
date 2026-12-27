package main

import (
	"encoding/json"
	"io/fs"

	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
)

func defaultRunScenario(simFS fs.FS, d flashsale.Design) (json.RawMessage, error) {
	var arg string
	if len(d.IDsOfKind("bots")) > 0 {
		arg = "snkrs-draw-mini"
	}
	return flashsale.ResolveScenario(simFS, arg)
}
