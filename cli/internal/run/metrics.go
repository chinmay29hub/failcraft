// Package run orchestrates one real-mode run: it resets the stack, sends the engine's buyer schedule,
// collects metrics into the engine's bucket format, and has the engine judge the result (spec §8.7).
package run

import (
	"encoding/json"
	"fmt"

	"github.com/chinmay29hub/failcraft/cli/internal/engine"
	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
)

// The metric vocabulary of P2a Task 11 (A6), shared by the model and the real run.
var (
	checkoutOutcomes = []string{engine.OutcomeOK, engine.OutcomeSoldOut, engine.OutcomePaymentFailed, engine.OutcomeLimitExceeded, engine.OutcomeError, engine.OutcomePending}
	buyerOutcomes    = append(append([]string{}, checkoutOutcomes...), engine.OutcomeTimeout)
	errorCodes       = []string{"40001", "timeout", "too_many_clients", "unique_violation"}
)

// RealMetricIDs lists every metric ID a real run can emit, with the outcome and code labels expanded.
func RealMetricIDs(d flashsale.Design, skus []string) []string {
	first := func(kind string) string {
		if ids := d.IDsOfKind(kind); len(ids) > 0 {
			return ids[0]
		}
		return ""
	}
	b, c, p := first("buyers"), first("checkout"), first("postgres")
	var ids []string
	for _, o := range buyerOutcomes {
		ids = append(ids, flashsale.MetricID("requests_total", "box", b, "outcome", o))
	}
	ids = append(ids, flashsale.MetricID("latency_ns", "box", b))
	for _, o := range checkoutOutcomes {
		ids = append(ids, flashsale.MetricID("requests_total", "box", c, "outcome", o))
	}
	for _, code := range errorCodes {
		ids = append(ids, flashsale.MetricID("errors_total", "box", c, "code", code))
	}
	for _, n := range []string{"retries_total", "pool_wait_ns", "queue_depth"} {
		ids = append(ids, flashsale.MetricID(n, "box", c))
	}
	ids = append(ids, flashsale.MetricID("db_connections", "box", p))
	for _, s := range skus {
		for _, n := range []string{"orders_confirmed_total", "stock_remaining", "stock_true", "oversold_units"} {
			ids = append(ids, flashsale.MetricID(n, "sku", s))
		}
	}
	return ids
}

// BuildRequest is the engine request of a real run: schema 1, the exact engine, 100 ms buckets.
func BuildRequest(design, scenario json.RawMessage, seed string, durationMS uint64) ([]byte, error) {
	params, err := json.Marshal(struct {
		Design   json.RawMessage `json:"design"`
		Scenario json.RawMessage `json:"scenario"`
	}{design, scenario})
	if err != nil {
		return nil, fmt.Errorf("build request: %w", err)
	}
	return json.Marshal(engine.RunRequest{
		SchemaVersion: 1, Sim: flashsale.SimID, Engine: "exact", Seed: seed, DurationMS: durationMS, Params: params,
		Options: engine.RunOptions{BucketMS: 100, MaxEvents: 50_000_000},
	})
}

// update marshals a RunUpdate; its types cannot fail to encode.
func update(v any) json.RawMessage {
	b, _ := json.Marshal(v)
	return b
}

func Progress(nowNs, events uint64) json.RawMessage {
	return update(struct {
		Type   string `json:"type"`
		NowNs  uint64 `json:"now_ns"`
		Events uint64 `json:"events_processed"`
	}{"progress", nowNs, events})
}

// Metrics publishes buckets; nil maps become {} because the readers expect objects.
func Metrics(buckets []engine.BucketSnapshot) json.RawMessage {
	out := make([]engine.BucketSnapshot, len(buckets))
	for i, b := range buckets {
		if b.Counters == nil {
			b.Counters = map[string]uint64{}
		}
		if b.Gauges == nil {
			b.Gauges = map[string]float64{}
		}
		if b.Histograms == nil {
			b.Histograms = map[string]engine.HistSummary{}
		}
		out[i] = b
	}
	return update(struct {
		Type    string                  `json:"type"`
		Buckets []engine.BucketSnapshot `json:"buckets"`
	}{"metrics", out})
}

func Done(s engine.RunSummary) json.RawMessage {
	return update(struct {
		Type    string            `json:"type"`
		Summary engine.RunSummary `json:"summary"`
	}{"done", s})
}

func Error(msg string) json.RawMessage {
	return update(struct {
		Type    string `json:"type"`
		Message string `json:"message"`
	}{"error", msg})
}
