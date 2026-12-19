package main

import (
	"context"
	"encoding/json"
	"fmt"
	"net/http"

	"github.com/chinmay29hub/failcraft/services/internal/expiry"
	"github.com/chinmay29hub/failcraft/services/internal/svc"
)

func main() { svc.Main("reservation-expiry", build) }

func build(ctx context.Context, raw []byte, getenv func(string) string) (http.Handler, func(), error) {
	var cfg expiry.Config
	if err := json.Unmarshal(raw, &cfg); err != nil {
		return nil, nil, fmt.Errorf("decode expiry configuration: %w", err)
	}
	service, err := expiry.New(ctx, cfg, getenv)
	if err != nil {
		return nil, nil, err
	}
	return service.Handler(), service.Close, nil
}
