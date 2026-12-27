package main

import (
	"context"
	"net/http"

	"github.com/chinmay29hub/failcraft/services/internal/outbox"
	"github.com/chinmay29hub/failcraft/services/internal/svc"
)

func main() { svc.Main("outbox-relay", build) }

func build(ctx context.Context, raw []byte, getenv func(string) string) (http.Handler, func(), error) {
	cfg, err := outbox.ParseConfig(raw)
	if err != nil {
		return nil, nil, err
	}
	relay, err := outbox.New(ctx, cfg, getenv)
	if err != nil {
		return nil, nil, err
	}
	return relay.Handler(), relay.Close, nil
}
