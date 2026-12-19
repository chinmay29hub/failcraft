package run

import (
	"context"
	"encoding/json"
	"errors"
	"slices"
	"testing"
	"time"

	"github.com/chinmay29hub/failcraft/cli/internal/assets"
	"github.com/chinmay29hub/failcraft/cli/internal/engine"
	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
)

func TestCollectorKubeMetricsCarryGaugesAndConsumeCountersOnce(t *testing.T) {
	const ready = `pods{box="dep",state="ready"}`
	const restarts = `restarts_total{box="dep"}`
	const cpu = `hpa_metric_pct{box="hpa"}`
	var call int
	c := NewCollector(CollectorConfig{KubeMetrics: func(context.Context) (KubeMetrics, error) {
		call++
		switch call {
		case 1:
			return KubeMetrics{
				Gauges:   map[string]float64{ready: 2, cpu: 70},
				Counters: map[string]uint64{restarts: 3},
			}, nil
		case 2:
			return KubeMetrics{}, errors.New("temporary read failure")
		default:
			return KubeMetrics{Gauges: map[string]float64{ready: 4}}, nil
		}
	}})
	c.gaugeTimeout = time.Second
	t.Cleanup(c.Wait)
	b, _ := c.Tick(t.Context(), 10)
	if b.Gauges[ready] != 2 || b.Gauges[cpu] != 70 || b.Counters[restarts] != 3 {
		t.Fatalf("first sample: %+v", b)
	}
	b, _ = c.Tick(t.Context(), 20)
	if b.Gauges[ready] != 2 || b.Gauges[cpu] != 70 || b.Counters[restarts] != 0 {
		t.Fatalf("failed sample did not preserve gauges and consume counters once: %+v", b)
	}
	b, _ = c.Tick(t.Context(), 30)
	if _, ok := b.Gauges[cpu]; b.Gauges[ready] != 4 || ok {
		t.Fatalf("new sample did not replace prior gauges: %+v", b)
	}
}

func TestRealKubeMetricIDsMatchModel(t *testing.T) {
	sim, err := assets.Sim(flashsale.SimID)
	if err != nil {
		t.Fatal(err)
	}
	_, raw, err := flashsale.ResolveDesign(sim, "16")
	if err != nil {
		t.Fatal(err)
	}
	var fixture struct {
		Boxes []json.RawMessage `json:"boxes"`
		Links []json.RawMessage `json:"links"`
	}
	if err := json.Unmarshal(raw, &fixture); err != nil {
		t.Fatal(err)
	}
	fixture.Boxes = append(fixture.Boxes, json.RawMessage(`{
		"id":"hpa","kind":"autoscaler","min_replicas":1,"max_replicas":6,
		"metric":{"kind":"cpu","target_pct":70,"source":"resource"},"scale_down_window_ms":300000
	}`))
	fixture.Links = append(fixture.Links, json.RawMessage(`{"from":"hpa","to":"dep","role":"scales"}`))
	raw, err = json.Marshal(fixture)
	if err != nil {
		t.Fatal(err)
	}
	d, err := flashsale.ParseDesign(raw)
	if err != nil {
		t.Fatal(err)
	}
	scenario, err := flashsale.ResolveScenario(sim, "")
	if err != nil {
		t.Fatal(err)
	}
	req, err := BuildRequest(raw, scenario, "000000000000002a", 60_000)
	if err != nil {
		t.Fatal(err)
	}
	_, updates, err := testEngine(t).Run(t.Context(), req)
	if err != nil {
		t.Fatal(err)
	}
	model := map[string]bool{}
	for _, update := range updates {
		var u struct {
			Buckets []engine.BucketSnapshot `json:"buckets"`
		}
		if err := json.Unmarshal(update, &u); err != nil {
			t.Fatal(err)
		}
		for _, b := range u.Buckets {
			for id := range b.Gauges {
				model[id] = true
			}
			for id := range b.Counters {
				model[id] = true
			}
		}
	}
	real := RealMetricIDs(d, nil)
	for _, id := range []string{
		`pods{box="dep",state="ready"}`, `pods_desired{box="dep"}`, `restarts_total{box="dep"}`,
		`hpa_desired{box="hpa"}`, `hpa_metric_pct{box="hpa"}`,
	} {
		if !model[id] || !slices.Contains(real, id) {
			t.Errorf("%s: model=%t real=%t", id, model[id], slices.Contains(real, id))
		}
	}
}
