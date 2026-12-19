package worker

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"io"

	"github.com/chinmay29hub/failcraft/services/internal/dist"
)

type Config struct {
	BoxID   string          `json:"box_id"`
	Replica uint32          `json:"replica"`
	Worker  json.RawMessage `json:"worker"`
	Queue   QueueLink       `json:"queue"`
	Orders  StoreLink       `json:"orders"`
	Stock   *StockLink      `json:"stock"`
	Payment *PaymentLink    `json:"payment"`
}

type QueueLink struct {
	BoxID  string          `json:"box_id"`
	Name   string          `json:"name"`
	Broker json.RawMessage `json:"broker"`
}

type StoreLink struct {
	BoxID    string `json:"box_id"`
	Strategy string `json:"strategy"`
	Expiry   bool   `json:"expiry"`
}

type StockLink struct {
	BoxID    string `json:"box_id"`
	Kind     string `json:"kind"`
	Strategy string `json:"strategy"`
}

type PaymentLink struct {
	BoxID          string `json:"box_id"`
	TimeoutMS      uint32 `json:"timeout_ms"`
	Capture        string `json:"capture,omitempty"`
	CaptureAfterMS uint32 `json:"capture_after_ms,omitempty"`
}

type retryPolicy struct {
	MaxAttempts uint32 `json:"max_attempts"`
	Backoff     struct {
		Kind   string `json:"kind"`
		MS     uint32 `json:"ms,omitempty"`
		BaseMS uint32 `json:"base_ms,omitempty"`
		CapMS  uint32 `json:"cap_ms,omitempty"`
	} `json:"backoff"`
}

type policy struct {
	Replicas          uint32      `json:"replicas"`
	Concurrency       uint32      `json:"concurrency"`
	PoolSize          uint32      `json:"pool_size"`
	ProcessTime       dist.Dist   `json:"process_time"`
	DBTimeoutMS       uint32      `json:"db_timeout_ms"`
	Retry             retryPolicy `json:"retry"`
	PaymentRetry      retryPolicy `json:"payment_retry"`
	Idempotent        bool        `json:"idempotent"`
	CrashProb         float64     `json:"crash_prob"`
	PoisonProb        float64     `json:"poison_prob"`
	RestartMS         uint32      `json:"restart_ms"`
	RejectBeforeStart bool        `json:"reject_before_start"`
}

func ParseConfig(raw []byte) (Config, error) {
	return decode[Config](raw)
}

func decode[T any](raw []byte) (T, error) {
	var value T
	dec := json.NewDecoder(bytes.NewReader(raw))
	dec.DisallowUnknownFields()
	if err := dec.Decode(&value); err != nil {
		return value, fmt.Errorf("decode worker configuration: %w", err)
	}
	if _, err := dec.Token(); !errors.Is(err, io.EOF) {
		return value, errors.New("worker configuration must contain one JSON value")
	}
	return value, nil
}

func parsePolicy(cfg Config) (policy, error) {
	p, err := decode[policy](cfg.Worker)
	if err != nil {
		return policy{}, err
	}
	switch {
	case cfg.BoxID == "" || cfg.Queue.Name == "" || cfg.Orders.BoxID == "":
		return policy{}, errors.New("worker requires a box ID, queue and order store")
	case p.Concurrency == 0 || p.PoolSize == 0 || p.PoolSize > 65535 || p.ProcessTime.Kind == "":
		return policy{}, errors.New("worker requires valid concurrency, pool size and process time")
	case p.CrashProb < 0 || p.CrashProb > 1 || p.PoisonProb < 0 || p.PoisonProb > 1:
		return policy{}, errors.New("worker crash and poison probabilities must be between 0 and 1")
	}
	return p, nil
}
