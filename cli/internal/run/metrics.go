// Package run orchestrates one real-mode run: it resets the stack, sends the engine's buyer schedule,
// collects metrics into the engine's bucket format, and has the engine judge the result (spec §8.7).
package run

import (
	"encoding/json"
	"errors"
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
	b, c, p := first("buyers"), first("checkout"), flashsale.StoreBoxID(d)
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
	if store, ok := d.Box(p); ok && flashsale.IsMySQLWire(store) { // InnoDB reports deadlocks (1213) as their own code
		ids = append(ids, flashsale.MetricID("errors_total", "box", c, "code", "deadlock"))
	}
	if store, ok := d.Box(p); ok && flashsale.PostgresReplicas(store) > 0 {
		ids = append(ids, flashsale.MetricID("failover_lost_writes_total", "box", p))
	}
	for _, s := range skus {
		for _, n := range []string{"orders_confirmed_total", "stock_remaining", "stock_true", "oversold_units"} {
			ids = append(ids, flashsale.MetricID(n, "sku", s))
		}
	}
	ids = append(ids, asyncMetricIDs(d, skus)...)
	for _, box := range d.Boxes {
		switch box.Kind {
		case "deployment":
			ids = append(ids,
				flashsale.MetricID("pods", "box", box.ID, "state", "ready"),
				flashsale.MetricID("pods_desired", "box", box.ID),
				flashsale.MetricID("restarts_total", "box", box.ID),
			)
			var r struct {
				Rollout struct {
					Kind string `json:"kind"`
				} `json:"rollout"`
			}
			if json.Unmarshal(box.Raw, &r) == nil && (r.Rollout.Kind == "canary" || r.Rollout.Kind == "blue_green") { // checkout's bad_release code too
				ids = append(ids, flashsale.MetricID("canary_requests_total", "box", box.ID), flashsale.MetricID("errors_total", "box", c, "code", "bad_release"))
			}
		case "autoscaler":
			ids = append(ids,
				flashsale.MetricID("hpa_desired", "box", box.ID),
				flashsale.MetricID("hpa_metric_pct", "box", box.ID),
			)
		}
	}
	return append(ids, admissionMetricIDs(d, b, c)...)
}

func admissionMetricIDs(d flashsale.Design, buyers, checkout string) []string {
	var ids []string
	add := func(box string, names ...string) {
		for _, name := range names {
			ids = append(ids, flashsale.MetricID(name, "box", box))
		}
	}
	outcomes := func(box string, names ...string) {
		for _, name := range names {
			ids = append(ids, flashsale.MetricID("requests_total", "box", box, "outcome", name))
		}
	}
	byActor := func(box, metric string) {
		for _, who := range []string{"human", "bot"} {
			ids = append(ids, flashsale.MetricID(metric, "box", box, "who", who))
		}
	}
	var gated bool
	for _, box := range d.Boxes {
		switch box.Kind {
		case "waiting_room":
			gated = true
			add(box.ID, "queue_depth", "active_sessions", "overshoot", "admitted_total", "sessions_expired_total", "wait_ns")
		case "lottery":
			gated = true
			outcomes(box.ID, "entered", "pass", "not_selected", "token_expired")
			add(box.ID, "entries_total", "losers_total")
			byActor(box.ID, "tokens_issued_total")
		case "bot_filter":
			gated = true
			outcomes(box.ID, "pass", "deny", "challenge", "tarpit")
			add(box.ID, "abandoned_total")
			byActor(box.ID, "blocked_total")
		case "bots":
			outcomes(box.ID, buyerOutcomes...)
			outcomes(box.ID, "entered", "not_selected", "blocked")
		}
	}
	if gated {
		outcomes(buyers, "entered", "not_selected", "blocked")
		outcomes(checkout, "blocked")
	}
	return ids
}

func asyncMetricIDs(d flashsale.Design, skus []string) []string {
	var ids []string
	add := func(box string, names ...string) {
		for _, name := range names {
			ids = append(ids, flashsale.MetricID(name, "box", box))
		}
	}
	for _, box := range d.Boxes {
		switch box.Kind {
		case "cache_kv":
			add(box.ID, "queue_depth", "failover_lost_writes_total")
			for _, outcome := range []string{"reserved", "sold_out"} {
				ids = append(ids, flashsale.MetricID("requests_total", "box", box.ID, "outcome", outcome))
			}
			for _, sku := range skus {
				ids = append(ids, flashsale.MetricID("stock_drift", "sku", sku))
			}
		case "queue_stream":
			add(box.ID, "queue_depth", "inflight", "published_total", "dead_letters_total")
		case "connection_pooler":
			add(box.ID, "server_connections", "client_connections")
		case "outbox_relay":
			add(box.ID, "outbox_pending", "published_total")
		case "reservation_expiry":
			add(box.ID, "expired_total")
		case "worker":
			add(box.ID, "crashes_total", "latency_ns")
			for _, outcome := range []string{"ok", "failed", "duplicate", "poison"} {
				ids = append(ids, flashsale.MetricID("requests_total", "box", box.ID, "outcome", outcome))
			}
		case "order_saga":
			add(box.ID, "retries_total", "compensations_total")
			if flashsale.SagaSlots(box) > 0 { // the model registers the gauges only with slots
				add(box.ID, "task_queue_backlog", "activity_slots_busy")
			}
		case "reconciler":
			for _, kind := range []string{"stock", "confirm", "cancel", "refund"} {
				ids = append(ids, flashsale.MetricID("reconciled_total", "box", box.ID, "kind", kind))
			}
		case "postgres":
			var raw struct {
				Strategy struct {
					Kind string `json:"kind"`
				} `json:"strategy"`
			}
			if json.Unmarshal(box.Raw, &raw) == nil && raw.Strategy.Kind == "group_commit" {
				add(box.ID, "batch_size")
			}
		}
	}
	return ids
}

// BuildRequest is the engine request of a real run: schema 1, the exact engine, 100 ms buckets.
func BuildRequest(design, scenario json.RawMessage, seed string, durationMS uint64) ([]byte, error) {
	if durationMS == 0 {
		return nil, errors.New("duration_ms must be at least 1: a run of zero length sends no requests and would pass every check")
	}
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

func PredictionUpdate(ref engine.ProfileRef, preds []engine.Prediction) json.RawMessage {
	return update(struct {
		Type        string              `json:"type"`
		Profile     engine.ProfileRef   `json:"profile"`
		Predictions []engine.Prediction `json:"predictions"`
	}{"prediction", ref, preds})
}

func Error(msg string) json.RawMessage {
	return update(struct {
		Type    string `json:"type"`
		Message string `json:"message"`
	}{"error", msg})
}
