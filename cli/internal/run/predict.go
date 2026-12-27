package run

import (
	"context"
	"encoding/json"
	"fmt"
	"maps"
	"math"
	"slices"
	"strings"

	"github.com/chinmay29hub/failcraft/cli/internal/engine"
	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
	"github.com/chinmay29hub/failcraft/cli/internal/profile"
)

type ModelRun func(context.Context, []byte) (engine.RunSummary, []json.RawMessage, error)

type Value struct {
	Metric string
	V      float64
}

// MetricNames is the order of the shared real-versus-model accuracy vectors.
var MetricNames = []string{
	"orders_confirmed", "sell_out_s", "ok", "sold_out", "limit_exceeded", "payment_failed",
	"client_failures", "latency_p50_ms", "latency_p99_ms", "retries_checkout", "errors_40001",
	"errors_timeout", "peak_queue_depth", "peak_db_connections",
}

func Extract(d flashsale.Design, s engine.RunSummary, buckets []engine.BucketSnapshot, durationMS uint64) ([]Value, error) {
	var summary struct {
		Latency engine.HistSummary `json:"latency"`
		Checks  []struct {
			ID    string  `json:"id"`
			Value float64 `json:"value"`
		} `json:"checks"`
	}
	if err := json.Unmarshal(s.SimSummary, &summary); err != nil {
		return nil, fmt.Errorf("decode flashsale summary: %w", err)
	}
	b, c, p := first(d, "buyers"), first(d, "checkout"), flashsale.StoreBoxID(d)
	queueID := flashsale.MetricID("queue_depth", "box", c)
	connsID := flashsale.MetricID("db_connections", "box", p)
	counts := make(map[string]uint64)
	stock := make(map[string]struct{})
	var orders uint64
	var peakQueue, peakConnections float64
	for _, bucket := range buckets {
		for id, n := range bucket.Counters {
			counts[id] += n
			if strings.HasPrefix(id, "orders_confirmed_total{sku=") {
				orders += n
			}
		}
		for id := range bucket.Gauges {
			if strings.HasPrefix(id, "stock_true{sku=") {
				stock[id] = struct{}{}
			}
		}
		peakQueue = max(peakQueue, bucket.Gauges[queueID])
		peakConnections = max(peakConnections, bucket.Gauges[connsID])
	}
	sellOut := float64(durationMS) / 1000
	stockIDs := slices.Sorted(maps.Keys(stock))
	for _, bucket := range buckets {
		var total float64
		for _, id := range stockIDs {
			total += bucket.Gauges[id]
		}
		if total <= 0.5 {
			sellOut = float64(bucket.EndNs) / 1e9
			break
		}
	}
	outcomes := func(outcome string) float64 {
		return float64(counts[flashsale.MetricID("requests_total", "box", b, "outcome", outcome)])
	}
	facts := map[string]float64{
		"orders_confirmed":    float64(orders),
		"sell_out_s":          sellOut,
		"ok":                  outcomes(engine.OutcomeOK),
		"sold_out":            outcomes(engine.OutcomeSoldOut),
		"limit_exceeded":      outcomes(engine.OutcomeLimitExceeded),
		"payment_failed":      outcomes(engine.OutcomePaymentFailed),
		"client_failures":     outcomes(engine.OutcomeError) + outcomes(engine.OutcomeTimeout),
		"latency_p50_ms":      float64(summary.Latency.P50Ns) / 1e6,
		"latency_p99_ms":      float64(summary.Latency.P99Ns) / 1e6,
		"retries_checkout":    float64(counts[flashsale.MetricID("retries_total", "box", c)]),
		"errors_40001":        float64(counts[flashsale.MetricID("errors_total", "box", c, "code", "40001")]),
		"errors_timeout":      float64(counts[flashsale.MetricID("errors_total", "box", c, "code", "timeout")]),
		"peak_queue_depth":    peakQueue,
		"peak_db_connections": peakConnections,
	}
	out := make([]Value, 0, len(MetricNames)+len(summary.Checks))
	for _, name := range MetricNames {
		out = append(out, Value{name, facts[name]})
	}
	for _, check := range summary.Checks {
		out = append(out, Value{"check:" + check.ID, check.Value})
	}
	return out, nil
}

func Accuracy(predicted, measured float64) float64 {
	scale := max(math.Abs(predicted), math.Abs(measured))
	if scale == 0 {
		return 1
	}
	return max(0, 1-math.Abs(predicted-measured)/scale)
}

func Compare(pred, meas []Value) []engine.MetricAccuracy {
	values := make(map[string]float64, len(pred))
	for _, v := range pred {
		values[v.Metric] = v.V
	}
	rows := make([]engine.MetricAccuracy, 0, len(meas))
	for _, v := range meas {
		p := values[v.Metric]
		delete(values, v.Metric)
		if p != 0 || v.V != 0 {
			rows = append(rows, engine.MetricAccuracy{
				Metric: v.Metric, Predicted: p, Measured: v.V, Accuracy: Accuracy(p, v.V),
			})
		}
	}
	for _, v := range pred {
		if p, ok := values[v.Metric]; ok && p != 0 {
			rows = append(rows, engine.MetricAccuracy{Metric: v.Metric, Predicted: p, Accuracy: Accuracy(p, 0)})
		}
	}
	return rows
}

func BucketsOf(updates []json.RawMessage) ([]engine.BucketSnapshot, error) {
	var buckets []engine.BucketSnapshot
	for _, raw := range updates {
		var u struct {
			Type    string                  `json:"type"`
			Buckets []engine.BucketSnapshot `json:"buckets"`
		}
		if err := json.Unmarshal(raw, &u); err != nil {
			return nil, fmt.Errorf("decode prediction update: %w", err)
		}
		if u.Type == "metrics" {
			buckets = append(buckets, u.Buckets...)
		}
	}
	return buckets, nil
}

// Predict compares model runs using a calibrated design against the completed real run.
func Predict(ctx context.Context, run ModelRun, request []byte, p engine.Profile, measured engine.RunFile) ([]engine.Prediction, []string) {
	req, d, err := applyPredictionProfile(request, p)
	if err != nil {
		return nil, []string{"profile not applied: " + err.Error()}
	}
	actual, err := Extract(d, measured.Summary, measured.Buckets, req.DurationMS)
	if err != nil {
		return nil, []string{"measured prediction metrics unavailable: " + err.Error()}
	}

	var preds []engine.Prediction
	var warnings []string
	for _, candidate := range []struct{ mode, warning string }{
		{"exact", "exact prediction failed: "}, {"flow", "flow prediction skipped: "},
	} {
		req.Engine = candidate.mode
		pred, err := predictOne(ctx, run, req, d, actual)
		if err != nil {
			warnings = append(warnings, candidate.warning+err.Error())
			continue
		}
		preds = append(preds, pred)
	}
	return preds, warnings
}

func applyPredictionProfile(request []byte, p engine.Profile) (engine.RunRequest, flashsale.Design, error) {
	var req engine.RunRequest
	if err := json.Unmarshal(request, &req); err != nil {
		return req, flashsale.Design{}, err
	}
	var params map[string]json.RawMessage
	if err := json.Unmarshal(req.Params, &params); err != nil {
		return req, flashsale.Design{}, err
	}
	design, _, err := profile.Apply(params["design"], p)
	if err != nil {
		return req, flashsale.Design{}, err
	}
	d, err := flashsale.ParseDesign(design)
	if err != nil {
		return req, d, err
	}
	params["design"] = design
	req.Params, err = json.Marshal(params)
	return req, d, err
}

func predictOne(ctx context.Context, run ModelRun, req engine.RunRequest, d flashsale.Design, actual []Value) (engine.Prediction, error) {
	raw, err := json.Marshal(req)
	if err != nil {
		return engine.Prediction{}, err
	}
	s, updates, err := run(ctx, raw)
	if err != nil {
		return engine.Prediction{}, err
	}
	buckets, err := BucketsOf(updates)
	if err != nil {
		return engine.Prediction{}, err
	}
	values, err := Extract(d, s, buckets, req.DurationMS)
	if err != nil {
		return engine.Prediction{}, err
	}
	return engine.Prediction{
		Engine: req.Engine, EngineVersion: s.EngineVersion, ResultHash: s.ResultHash, Metrics: Compare(values, actual),
	}, nil
}

func publishResult(ctx context.Context, run ModelRun, o Options, rf *engine.RunFile, pub Publisher) {
	if o.Profile != nil {
		ref := profile.Ref(*o.Profile)
		rf.Profile = &ref
		preds, warnings := Predict(ctx, run, o.Request, *o.Profile, *rf)
		rf.Predictions = preds
		if o.Warn != nil {
			for _, warning := range warnings {
				o.Warn(warning)
			}
		}
		if len(preds) > 0 {
			pub([]json.RawMessage{PredictionUpdate(ref, preds)})
		}
	}
	pub([]json.RawMessage{Done(rf.Summary)})
}
