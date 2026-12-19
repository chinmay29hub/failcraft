package main

import (
	"context"
	"net/http"

	"github.com/chinmay29hub/failcraft/services/internal/svc"
	"github.com/chinmay29hub/failcraft/services/internal/worker"
)

func main() { svc.Main("worker", build) }

func build(ctx context.Context, raw []byte, getenv func(string) string) (http.Handler, func(), error) {
	cfg, err := worker.ParseConfig(raw)
	if err != nil {
		return nil, nil, err
	}
	w, err := worker.New(ctx, cfg, getenv)
	if err != nil {
		return nil, nil, err
	}
	return w.Handler(), w.Close, nil
}
