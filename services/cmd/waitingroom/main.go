package main

import (
	"context"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"

	"github.com/chinmay29hub/failcraft/services/internal/gate"
	"github.com/chinmay29hub/failcraft/services/internal/svc"
)

func main() { svc.Main("waitingroom", build) }

func build(_ context.Context, raw []byte, env func(string) string) (http.Handler, func(), error) {
	var cfg gate.Config
	if err := json.Unmarshal(raw, &cfg); err != nil {
		return nil, nil, fmt.Errorf("decode configuration: %w", err)
	}
	if cfg.Kind != "waiting_room" {
		return nil, nil, errors.New("configuration kind must be waiting_room")
	}
	var policy gate.WaitingConfig
	if err := json.Unmarshal(cfg.Policy, &policy); err != nil {
		return nil, nil, fmt.Errorf("decode waiting-room policy: %w", err)
	}
	key, err := hex.DecodeString(env("FAILCRAFT_GATE_KEY"))
	if err != nil || len(key) != 32 {
		return nil, nil, errors.New("FAILCRAFT_GATE_KEY must be 32 hex-encoded bytes")
	}
	metrics := svc.NewMetrics()
	room, err := gate.NewWaitingRoom(policy, cfg.BoxID, metrics)
	if err != nil {
		return nil, nil, err
	}
	service, err := gate.New(cfg, key, room, metrics)
	if err != nil {
		return nil, nil, err
	}
	return service.Handler(), nil, nil
}
