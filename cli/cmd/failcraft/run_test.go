package main

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"slices"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/chinmay29hub/failcraft/cli/internal/assets"
	"github.com/chinmay29hub/failcraft/cli/internal/docker"
	"github.com/chinmay29hub/failcraft/cli/internal/engine"
	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
	realrun "github.com/chinmay29hub/failcraft/cli/internal/run"
	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

func TestPrintChecksShowsEstimateAndFirstWitness(t *testing.T) {
	sim := `{"checks":[
	  {"id":"oversold","status":"fail","value":1,"witnesses":[[1,2]]},
	  {"id":"undersold","status":"warn","value":2,"witnesses":[],"estimate":true}],
	 "witness_events":[{"id":1,"t_ns":1500000000,"box":"pg","buyer":3,"attempt":0,"kind":{"type":"read","sku":"s","value":1}},
	                   {"id":2,"t_ns":1600000000,"box":"pg","buyer":4,"attempt":0,"kind":{"type":"write","sku":"s","value":0}}]}`
	out := &bytes.Buffer{}
	printChecks(&app{out: out, errOut: &bytes.Buffer{}}, engine.RunSummary{SimSummary: json.RawMessage(sim)})
	for _, want := range []string{"oversold", "fail", "undersold", "warn", "(estimate)", "witness: read by buyer 3 at 1.500s; write by buyer 4 at 1.600s"} {
		if !strings.Contains(out.String(), want) {
			t.Errorf("output lacks %q:\n%s", want, out)
		}
	}
}

func TestPrintPredictionsHasNoVerdict(t *testing.T) {
	a, out, _ := testApp()
	printPredictions(a, []engine.Prediction{{
		Engine: "exact", Metrics: []engine.MetricAccuracy{{Metric: "orders_confirmed", Predicted: 8, Measured: 10, Accuracy: 0.8}},
	}})
	for _, want := range []string{"PREDICTED(exact)", "MEASURED", "ACCURACY", "orders_confirmed", "80.0%", "accuracy = 1 −"} {
		if !strings.Contains(out.String(), want) {
			t.Errorf("missing %q in %s", want, out)
		}
	}
	for _, unwanted := range []string{"PASS", "FAIL", "WARN", "PREDICTED(flow)"} {
		if strings.Contains(out.String(), unwanted) {
			t.Errorf("unexpected %q in %s", unwanted, out)
		}
	}
}

func TestPrintSavedShowsRunFilePath(t *testing.T) {
	out := &bytes.Buffer{}
	printSaved(&app{out: out, errOut: &bytes.Buffer{}}, "/h", "r1")
	for _, want := range []string{"run saved: r1", "file: /h/runs/r1/run.json.gz", "failcraft export r1"} {
		if !strings.Contains(out.String(), want) {
			t.Errorf("output lacks %q:\n%s", want, out)
		}
	}
}

func TestProgressLine(t *testing.T) {
	p := &progress{buyersBox: "buyers", planned: 2000}
	p.publish([]json.RawMessage{
		realrun.Progress(1_200_000_000, 1234),
		realrun.Metrics([]engine.BucketSnapshot{{Counters: map[string]uint64{
			`requests_total{box="buyers",outcome="ok"}`: 480, `requests_total{box="buyers",outcome="sold_out"}`: 300,
			`requests_total{box="buyers",outcome="error"}`: 10, `requests_total{box="buyers",outcome="timeout"}`: 2,
		}, Histograms: map[string]engine.HistSummary{`latency_ns{box="buyers"}`: {P99Ns: 230_000_000}}}}),
	})
	if got, want := p.line(), "t=1.2s  sent 1234/2000  ok 480  sold_out 300  errors 12  p99 230ms"; got != want {
		t.Errorf("got %q\nwant %q", got, want)
	}
}

// A fault run killed mid-pause leaves Postgres frozen; connecting to it would hang. The next
// run's stackDeps sees the paused target and undoes the faults before it connects.
func TestStackDepsUndoesALeftoverPauseBeforeConnecting(t *testing.T) {
	home := t.TempDir()
	t.Setenv("FAILCRAFT_HOME", home)
	simFS, err := assets.Sim("flashsale")
	if err != nil {
		t.Fatal(err)
	}
	_, design, err := flashsale.ResolveDesign(simFS, "4")
	if err != nil {
		t.Fatal(err)
	}
	if err := stack.SaveState(home, stack.State{Sim: "flashsale", Project: "failcraft-flashsale", Design: design}); err != nil {
		t.Fatal(err)
	}
	var toxiReset atomic.Bool
	toxi := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		toxiReset.Store(toxiReset.Load() || r.URL.Path == "/reset")
		w.WriteHeader(http.StatusNoContent)
	}))
	t.Cleanup(toxi.Close)
	toxiPort := toxi.Listener.Addr().(*net.TCPAddr).Port
	var mu sync.Mutex
	var calls []string
	pgState := "paused"
	exec := func(_ context.Context, _ io.Writer, args ...string) ([]byte, error) {
		mu.Lock()
		defer mu.Unlock()
		calls = append(calls, strings.Join(args, " "))
		switch {
		case slices.Contains(args, "unpause") && slices.Contains(args, "pg"):
			pgState = "running"
		case slices.Contains(args, "ps"):
			// Port 1 refuses connections: once unpaused, the connect fails fast instead of hanging.
			return fmt.Appendf(nil, `{"Service":"pg","State":%q,"Publishers":[{"TargetPort":5432,"PublishedPort":1}]}
{"Service":"lb","State":"running","Publishers":[{"TargetPort":8080,"PublishedPort":2}]}
{"Service":"checkout-1","State":"running","Publishers":[{"TargetPort":8080,"PublishedPort":3}]}
{"Service":"pay","State":"running","Publishers":[{"TargetPort":8080,"PublishedPort":4}]}
{"Service":"fc-toxiproxy","State":"running","Publishers":[{"TargetPort":8474,"PublishedPort":%d}]}
`, pgState, toxiPort), nil
		}
		return nil, nil
	}
	a := &app{out: &bytes.Buffer{}, errOut: &bytes.Buffer{}, docker: docker.Client{Exec: exec}}
	ctx, cancel := context.WithTimeout(t.Context(), 2*time.Second)
	defer cancel()
	if _, _, _, err := a.stackDeps(ctx, "flashsale"); err == nil {
		t.Fatal("connected to a fake Postgres")
	}
	mu.Lock()
	defer mu.Unlock()
	if !toxiReset.Load() || pgState != "running" {
		t.Fatalf("toxiproxy reset %v, pg %s; docker calls:\n%s", toxiReset.Load(), pgState, strings.Join(calls, "\n"))
	}
}
