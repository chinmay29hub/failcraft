package outbox

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"io"
)

type Config struct {
	BoxID  string          `json:"box_id"`
	Relay  json.RawMessage `json:"relay"`
	Source StoreLink       `json:"source"`
	Queue  QueueLink       `json:"queue"`
}

type StoreLink struct {
	BoxID    string `json:"box_id"`
	Strategy string `json:"strategy"`
}

type QueueLink struct {
	BoxID  string          `json:"box_id"`
	Name   string          `json:"name"`
	Broker json.RawMessage `json:"broker"`
}

type pollingConfig struct {
	Mode struct {
		Kind       string `json:"kind"`
		IntervalMS uint32 `json:"interval_ms"`
		Batch      uint32 `json:"batch"`
	} `json:"mode"`
	CrashProb float64 `json:"crash_prob"`
	RestartMS uint32  `json:"restart_ms"`
}

func ParseConfig(raw []byte) (Config, error) {
	var cfg Config
	dec := json.NewDecoder(bytes.NewReader(raw))
	dec.DisallowUnknownFields()
	if err := dec.Decode(&cfg); err != nil {
		return Config{}, fmt.Errorf("decode relay configuration: %w", err)
	}
	if _, err := dec.Token(); !errors.Is(err, io.EOF) {
		return Config{}, errors.New("relay configuration must contain one JSON value")
	}
	return cfg, nil
}

func parsePolling(raw json.RawMessage) (pollingConfig, error) {
	var policy pollingConfig
	if err := json.Unmarshal(raw, &policy); err != nil {
		return pollingConfig{}, fmt.Errorf("decode relay policy: %w", err)
	}
	switch policy.Mode.Kind {
	case "cdc":
		return pollingConfig{}, errors.New("outbox_relay mode cdc runs for real in P9 (Debezium)")
	case "polling":
	default:
		return pollingConfig{}, errors.New("outbox_relay mode must be polling")
	}
	if policy.Mode.Batch == 0 || policy.Mode.IntervalMS == 0 || policy.CrashProb < 0 || policy.CrashProb > 1 {
		return pollingConfig{}, errors.New("polling requires a positive interval and batch and a crash probability between 0 and 1")
	}
	return policy, nil
}
