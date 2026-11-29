package svc

import (
	"context"
	"encoding/base64"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"

	"github.com/HdrHistogram/hdrhistogram-go"
)

func TestMetricIDSortsLabels(t *testing.T) {
	if got, want := MetricID("requests_total", "outcome", "ok", "box", "lb"), `requests_total{box="lb",outcome="ok"}`; got != want {
		t.Errorf("got %s, want %s", got, want)
	}
	if got := MetricID("queue_depth"); got != "queue_depth" {
		t.Errorf("got %s", got)
	}
}

func TestDrainZeroesCountersKeepsGauges(t *testing.T) {
	m := NewMetrics()
	m.Inc("a", 2)
	m.Inc("a", 3)
	m.SetGauge("g", 1.5)
	m.Observe("h", 1000)
	d := m.Drain()
	if d.Counters["a"] != 5 || d.Gauges["g"] != 1.5 || d.Histograms["h"] == "" {
		t.Fatalf("first drain: %+v", d)
	}
	d = m.Drain()
	if len(d.Counters) != 0 || len(d.Histograms) != 0 || d.Gauges["g"] != 1.5 {
		t.Fatalf("second drain: %+v", d)
	}
	m.Inc("a", 1)
	m.Reset()
	if d = m.Drain(); len(d.Counters) != 0 || len(d.Gauges) != 0 {
		t.Fatalf("after reset: %+v", d)
	}
}

func TestDrainedHistogramDecodes(t *testing.T) {
	m := NewMetrics()
	for us := int64(1); us <= 1000; us++ {
		m.Observe("lat", us*1000)
	}
	raw, err := base64.StdEncoding.DecodeString(m.Drain().Histograms["lat"])
	if err != nil {
		t.Fatal(err)
	}
	h, err := hdrhistogram.Decode(raw)
	if err != nil {
		t.Fatal(err)
	}
	if h.TotalCount() != 1000 {
		t.Fatalf("total %d", h.TotalCount())
	}
	if got := float64(h.ValueAtQuantile(99)); got < 990_000*0.99 || got > 990_000*1.01 {
		t.Fatalf("p99 %v ns", got)
	}
}

func TestDecodeJSONRejectsUnknownAndLarge(t *testing.T) {
	type body struct {
		A   int    `json:"a"`
		Pad string `json:"pad"`
	}
	decode := func(s string) error {
		r := httptest.NewRequestWithContext(context.Background(), http.MethodPost, "/", strings.NewReader(s))
		var v body
		return DecodeJSON(httptest.NewRecorder(), r, &v)
	}
	if err := decode(`{"a":1}`); err != nil {
		t.Fatalf("valid: %v", err)
	}
	if decode(`{"a":1,"b":2}`) == nil {
		t.Error("unknown field accepted")
	}
	if decode(`{"a":1}{"a":2}`) == nil {
		t.Error("two values accepted")
	}
	if decode(`{"a":1,"pad":"`+strings.Repeat("x", 65<<10)+`"}`) == nil {
		t.Error("65 KiB body accepted")
	}
}
