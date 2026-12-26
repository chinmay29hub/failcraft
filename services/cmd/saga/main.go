// Command saga runs the Temporal worker of the order saga; `saga health` is the container healthcheck.
package main

import (
	"context"
	"net/http"

	"github.com/chinmay29hub/failcraft/services/internal/saga"
	"github.com/chinmay29hub/failcraft/services/internal/svc"
)

func main() { svc.Main("saga", build) }

func build(_ context.Context, raw []byte, _ func(string) string) (http.Handler, func(), error) {
	cfg, err := saga.ParseConfig(raw)
	if err != nil {
		return nil, nil, err
	}
	return saga.New(cfg)
}
