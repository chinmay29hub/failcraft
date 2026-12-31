package run

import (
	"context"
	"encoding/json"
	"errors"
	"os"
	"reflect"
	"slices"
	"strings"
	"testing"

	"github.com/chinmay29hub/failcraft/cli/internal/assets"
	"github.com/chinmay29hub/failcraft/cli/internal/engine"
	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
)

func TestAccuracy(t *testing.T) {
	for _, tc := range []struct{ pred, meas, want float64 }{
		{0, 0, 1}, {100, 100, 1}, {80, 100, 0.8}, {100, 80, 0.8}, {0, 5, 0}, {-5, 5, 0}, {-4, -5, 0.8},
	} {
		if got := Accuracy(tc.pred, tc.meas); got != tc.want {
			t.Errorf("Accuracy(%g, %g) = %g, want %g", tc.pred, tc.meas, got, tc.want)
		}
	}
}

func TestCompareDropsBothZeroRows(t *testing.T) {
	pred := []Value{{"ok", 90}, {"errors_40001", 0}, {"payment_failed", 2}}
	meas := []Value{{"ok", 100}, {"errors_40001", 0}, {"sold_out", 3}}
	want := []engine.MetricAccuracy{
		{Metric: "ok", Predicted: 90, Measured: 100, Accuracy: 0.9},
		{Metric: "sold_out", Measured: 3},
		{Metric: "payment_failed", Predicted: 2},
	}
	if got := Compare(pred, meas); !reflect.DeepEqual(got, want) {
		t.Fatalf("Compare = %+v, want %+v", got, want)
	}
}

func TestMetricNamesMatchVectorFile(t *testing.T) {
	data, err := os.ReadFile("../../../testdata/calibration/accuracy-metrics.json")
	if err != nil {
		t.Fatal(err)
	}
	var vector struct{ Metrics []string }
	if err := json.Unmarshal(data, &vector); err != nil {
		t.Fatal(err)
	}
	if !slices.Equal(MetricNames, vector.Metrics) {
		t.Fatalf("metric names = %v, want %v", MetricNames, vector.Metrics)
	}
}

func testPredictionInput(t *testing.T, preset string, ms uint64) ([]byte, flashsale.Design, engine.Profile) {
	t.Helper()
	fsys, err := assets.Sim("flashsale")
	if err != nil {
		t.Fatal(err)
	}
	_, design, err := flashsale.ResolveDesign(fsys, preset)
	if err != nil {
		t.Fatal(err)
	}
	scenario, err := flashsale.ResolveScenario(fsys, "")
	if err != nil {
		t.Fatal(err)
	}
	request, err := BuildRequest(design, scenario, "000000000000002a", ms)
	if err != nil {
		t.Fatal(err)
	}
	d, err := flashsale.ParseDesign(design)
	if err != nil {
		t.Fatal(err)
	}
	p := engine.Profile{
		SchemaVersion: 1, Sim: "flashsale", ID: "local", Name: "Local profile", Source: "calibrated", Created: "2026-12-01T00:00:00Z",
	}
	return request, d, p
}

func TestExtractFromModelRun(t *testing.T) {
	req, d, _ := testPredictionInput(t, "1", 10_000)
	s, updates, err := testEngine(t).Run(t.Context(), req)
	if err != nil {
		t.Fatal(err)
	}
	buckets, err := BucketsOf(updates)
	if err != nil {
		t.Fatal(err)
	}
	values, err := Extract(d, s, buckets, 10_000)
	if err != nil {
		t.Fatal(err)
	}
	got := make(map[string]float64)
	for _, v := range values {
		got[v.Metric] = v.V
	}
	var summary struct {
		SKUs []struct{ Confirmed uint64 }
	}
	if err := json.Unmarshal(s.SimSummary, &summary); err != nil {
		t.Fatal(err)
	}
	var confirmed uint64
	for _, sku := range summary.SKUs {
		confirmed += sku.Confirmed
	}
	if got["orders_confirmed"] != float64(confirmed) || got["check:oversold"] <= 0 || got["latency_p99_ms"] <= 0 ||
		got["sell_out_s"] <= 0 || got["sell_out_s"] > 10 {
		t.Fatalf("metrics = %v, summary confirmed = %d", got, confirmed)
	}
}

func TestExtractFromAsyncRealRun(t *testing.T) {
	_, d, _ := testPredictionInput(t, "8", 1000)
	// a real async-order run: the worker confirms orders without an orders_confirmed_total counter,
	// and the first bucket closes before the first stock sample
	s := engine.RunSummary{SimSummary: json.RawMessage(`{"skus":[{"confirmed":496}],"checks":[]}`)}
	stock := `stock_true{sku="sku-0"}`
	buckets := []engine.BucketSnapshot{
		{EndNs: 100e6, Gauges: map[string]float64{}},
		{EndNs: 200e6, Gauges: map[string]float64{stock: 261}},
		{EndNs: 300e6, Gauges: map[string]float64{stock: 0}},
	}
	values, err := Extract(d, s, buckets, 1000)
	if err != nil {
		t.Fatal(err)
	}
	got := make(map[string]float64)
	for _, v := range values {
		got[v.Metric] = v.V
	}
	if got["orders_confirmed"] != 496 || got["sell_out_s"] != 0.3 {
		t.Fatalf("orders_confirmed = %v, sell_out_s = %v; want 496, 0.3", got["orders_confirmed"], got["sell_out_s"])
	}
}

func TestPredictIsDeterministic(t *testing.T) {
	req, _, p := testPredictionInput(t, "4", 1000)
	e := testEngine(t)
	measured := engine.RunFile{Summary: engine.RunSummary{SimSummary: json.RawMessage(`{}`)}}
	a, aw := Predict(t.Context(), e.Run, req, p, measured)
	b, bw := Predict(t.Context(), e.Run, req, p, measured)
	if len(a) == 0 || a[0].Engine != "exact" || a[0].ResultHash == "" || !reflect.DeepEqual(a, b) || !slices.Equal(aw, bw) {
		t.Fatalf("predictions differ or missing: %+v %v, %+v %v", a, aw, b, bw)
	}
	modes := make([]string, 0, len(a))
	for _, p := range a {
		modes = append(modes, p.Engine)
	}
	t.Logf("embedded model predictions = %v, warnings = %v", modes, aw)
}

func TestPredictAppliesProfile(t *testing.T) {
	req, _, p := testPredictionInput(t, "4", 1000)
	cap := uint32(2)
	p.Components = []engine.ComponentProfile{{Kind: "postgres", CPUCoresCap: &cap, Method: "Test cap"}}
	var gotEngines []string
	run := func(_ context.Context, raw []byte) (engine.RunSummary, []json.RawMessage, error) {
		var in engine.RunRequest
		if err := json.Unmarshal(raw, &in); err != nil {
			t.Fatal(err)
		}
		gotEngines = append(gotEngines, in.Engine)
		var params struct {
			Design struct {
				Boxes []struct {
					CPUCores uint32 `json:"cpu_cores"`
				} `json:"boxes"`
			}
		}
		if err := json.Unmarshal(in.Params, &params); err != nil {
			t.Fatal(err)
		}
		if params.Design.Boxes[3].CPUCores != cap || in.Seed != "000000000000002a" || in.DurationMS != 1000 ||
			in.Options.BucketMS != 100 {
			t.Fatalf("prediction input = %+v", in)
		}
		return engine.RunSummary{SimSummary: json.RawMessage(`{}`)}, nil, nil
	}
	preds, warnings := Predict(t.Context(), run, req, p, engine.RunFile{Summary: engine.RunSummary{SimSummary: json.RawMessage(`{}`)}})
	if !slices.Equal(gotEngines, []string{"exact", "flow"}) || len(preds) != 2 || len(warnings) != 0 {
		t.Fatalf("engines %v, predictions %+v, warnings %v", gotEngines, preds, warnings)
	}
}

func TestPredictSkipsFailingFlow(t *testing.T) {
	req, _, p := testPredictionInput(t, "4", 1000)
	run := func(_ context.Context, raw []byte) (engine.RunSummary, []json.RawMessage, error) {
		var in engine.RunRequest
		if err := json.Unmarshal(raw, &in); err != nil {
			t.Fatal(err)
		}
		if in.Engine == "flow" {
			return engine.RunSummary{}, nil, errors.New(`engine must be "exact"`)
		}
		return engine.RunSummary{SimSummary: json.RawMessage(`{}`)}, nil, nil
	}
	preds, warnings := Predict(t.Context(), run, req, p, engine.RunFile{Summary: engine.RunSummary{SimSummary: json.RawMessage(`{}`)}})
	if len(preds) != 1 || preds[0].Engine != "exact" || !slices.Equal(warnings, []string{`flow prediction skipped: engine must be "exact"`}) {
		t.Fatalf("predictions %+v, warnings %v", preds, warnings)
	}
}

func TestPredictExactFailureKeepsRun(t *testing.T) {
	req, _, p := testPredictionInput(t, "4", 1000)
	run := func(context.Context, []byte) (engine.RunSummary, []json.RawMessage, error) {
		return engine.RunSummary{}, nil, errors.New("broken model")
	}
	rf := engine.RunFile{Summary: engine.RunSummary{ResultHash: "real hash", SimSummary: json.RawMessage(`{}`)}}
	var warnings []string
	var updates []json.RawMessage
	publishResult(t.Context(), run, Options{Request: req, Profile: &p, Warn: func(msg string) {
		warnings = append(warnings, msg)
	}}, &rf, func(us []json.RawMessage) {
		updates = append(updates, us...)
	})
	if rf.Profile == nil || rf.Profile.ID != p.ID || len(rf.Predictions) != 0 || rf.Summary.ResultHash != "real hash" ||
		!slices.Equal(warnings, []string{"exact prediction failed: broken model", "flow prediction skipped: broken model"}) {
		t.Fatalf("real result %+v, warnings %v", rf, warnings)
	}
	if len(updates) != 1 || !strings.Contains(string(updates[0]), `"type":"done"`) {
		t.Fatalf("unexpected updates %s", updates)
	}
}

// The real run keeps completing requests after duration_ms; the exact model drains as long, the flow model cannot.
func TestPredictDrainsExactToTheLastMeasuredBucket(t *testing.T) {
	req, _, p := testPredictionInput(t, "4", 3000)
	drains := map[string]uint64{}
	run := func(_ context.Context, raw []byte) (engine.RunSummary, []json.RawMessage, error) {
		var in engine.RunRequest
		if err := json.Unmarshal(raw, &in); err != nil {
			t.Fatal(err)
		}
		if in.DurationMS != 3000 {
			t.Errorf("%s: duration_ms %d, want 3000", in.Engine, in.DurationMS)
		}
		drains[in.Engine] = in.Options.DrainMS
		return engine.RunSummary{SimSummary: json.RawMessage(`{}`)}, nil, nil
	}
	measured := engine.RunFile{Summary: engine.RunSummary{SimSummary: json.RawMessage(`{}`)}, Buckets: []engine.BucketSnapshot{
		{EndNs: 100_000_000, Counters: map[string]uint64{"x": 1}},
		{EndNs: 9_650_000_001, Counters: map[string]uint64{"x": 2}},
		{EndNs: 20_000_000_000, Counters: map[string]uint64{"x": 0}}, // settle time with nothing counted
	}}
	var in engine.RunRequest
	if err := json.Unmarshal(req, &in); err != nil {
		t.Fatal(err)
	}
	timeout := scenarioTimeoutMS(in.Params)
	if timeout == 0 || drainMS(measured.Buckets, 3000) != 6651 {
		t.Fatalf("timeout %d, measured drain %d", timeout, drainMS(measured.Buckets, 3000))
	}
	if _, warnings := Predict(t.Context(), run, req, p, measured); len(warnings) != 0 || drains["exact"] != max(6651, timeout) || drains["flow"] != 0 {
		t.Fatalf("drains %v, warnings %v", drains, warnings)
	}
	if got := scenarioTimeoutMS(json.RawMessage(`{"scenario":{"buyers":{"timeout_ms":12000}}}`)); got != 12000 {
		t.Fatalf("timeout %d, want 12000", got)
	}
	if got := drainMS(measured.Buckets[:1], 3000); got != 0 {
		t.Fatalf("a run that ended before duration_ms drains %d ms", got)
	}
}

// A drain the model cannot take (say over its attempt budget) falls back to no drain, with a warning.
func TestPredictFallsBackWithoutTheDrain(t *testing.T) {
	req, _, p := testPredictionInput(t, "4", 3000)
	run := func(_ context.Context, raw []byte) (engine.RunSummary, []json.RawMessage, error) {
		var in engine.RunRequest
		if err := json.Unmarshal(raw, &in); err != nil {
			t.Fatal(err)
		}
		if in.Options.DrainMS > 0 {
			return engine.RunSummary{}, nil, errors.New("design: probes and retries exceed the attempt budget")
		}
		return engine.RunSummary{SimSummary: json.RawMessage(`{}`)}, nil, nil
	}
	measured := engine.RunFile{Summary: engine.RunSummary{SimSummary: json.RawMessage(`{}`)}, Buckets: []engine.BucketSnapshot{
		{EndNs: 5_000_000_000, Counters: map[string]uint64{"x": 1}},
	}}
	preds, warnings := Predict(t.Context(), run, req, p, measured)
	if len(preds) != 2 || len(warnings) != 1 || !strings.Contains(warnings[0], "without the drain") {
		t.Fatalf("predictions %+v, warnings %v", preds, warnings)
	}
}
