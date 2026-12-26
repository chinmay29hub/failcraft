package run

import (
	"context"
	"encoding/json"
	"os"
	"slices"
	"sort"
	"strings"
	"sync"
	"testing"

	"github.com/chinmay29hub/failcraft/cli/internal/assets"
	"github.com/chinmay29hub/failcraft/cli/internal/engine"
	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
)

var sharedEngine = sync.OnceValues(func() (*engine.Engine, error) {
	wasm, err := assets.EngineWasm()
	if err != nil {
		return nil, err
	}
	return engine.New(context.Background(), wasm)
})

func testEngine(t *testing.T) *engine.Engine {
	t.Helper()
	e, err := sharedEngine()
	if err != nil {
		t.Fatal(err)
	}
	return e
}

func TestMain(m *testing.M) {
	code := m.Run()
	if e, err := sharedEngine(); err == nil {
		_ = e.Close(context.Background())
	}
	os.Exit(code)
}

// parseID splits name{k="v",...} into the name and its labels.
func parseID(id string) (string, map[string]string) {
	name, rest, ok := strings.Cut(id, "{")
	labels := map[string]string{}
	if !ok {
		return name, labels
	}
	for _, kv := range strings.Split(strings.TrimSuffix(rest, "}"), ",") {
		k, v, _ := strings.Cut(kv, "=")
		labels[k] = strings.Trim(v, `"`)
	}
	return name, labels
}

func keysOf(m map[string]string) []string {
	k := make([]string, 0, len(m))
	for key := range m {
		k = append(k, key)
	}
	sort.Strings(k)
	return k
}

func TestRealMetricsMatchModel(t *testing.T) {
	e := testEngine(t)
	simFS, err := assets.Sim("flashsale")
	if err != nil {
		t.Fatal(err)
	}
	scenario, err := flashsale.ResolveScenario(simFS, "")
	if err != nil {
		t.Fatal(err)
	}
	var sc struct {
		SKUs []struct {
			ID string `json:"id"`
		} `json:"skus"`
	}
	if err := json.Unmarshal(scenario, &sc); err != nil {
		t.Fatal(err)
	}
	var skus []string
	for _, s := range sc.SKUs {
		skus = append(skus, s.ID)
	}

	model := map[string]bool{} // union of the model's metric IDs
	var firstDesign flashsale.Design
	for i, arg := range []string{"1", "2", "3", "4", "1rr"} {
		var raw json.RawMessage
		if arg == "1rr" { // the only configuration that emits errors_total
			_, raw, err = flashsale.ResolveDesign(simFS, "1")
			if err != nil {
				t.Fatal(err)
			}
			var d map[string]any
			if err := json.Unmarshal(raw, &d); err != nil {
				t.Fatal(err)
			}
			d["boxes"].([]any)[3].(map[string]any)["isolation"] = "repeatable_read"
			if raw, err = json.Marshal(d); err != nil {
				t.Fatal(err)
			}
		} else if _, raw, err = flashsale.ResolveDesign(simFS, arg); err != nil {
			t.Fatal(err)
		}
		if i == 0 {
			if firstDesign, err = flashsale.ParseDesign(raw); err != nil {
				t.Fatal(err)
			}
		}
		req, err := BuildRequest(raw, scenario, "000000000000002a", 10000)
		if err != nil {
			t.Fatal(err)
		}
		_, updates, err := e.Run(context.Background(), req)
		if err != nil {
			t.Fatalf("%s: %v", arg, err)
		}
		for _, u := range updates {
			var m struct {
				Type    string                  `json:"type"`
				Buckets []engine.BucketSnapshot `json:"buckets"`
			}
			if err := json.Unmarshal(u, &m); err != nil {
				t.Fatal(err)
			}
			for _, b := range m.Buckets {
				for id := range b.Counters {
					model[id] = true
				}
				for id := range b.Gauges {
					model[id] = true
				}
				for id := range b.Histograms {
					model[id] = true
				}
			}
		}
	}

	outcomes := []string{"ok", "sold_out", "payment_failed", "limit_exceeded", "error", "pending", "timeout"}
	codes := []string{"40001", "timeout", "too_many_clients", "unique_violation"}
	for id := range model { // the model only uses the A6 vocabulary
		name, l := parseID(id)
		if o, ok := l["outcome"]; ok && name == "requests_total" && (l["box"] == "buyers" || l["box"] == "checkout") && !slices.Contains(outcomes, o) {
			t.Errorf("model outcome in %s is not in the A6 list", id)
		}
		if c, ok := l["code"]; ok && !slices.Contains(codes, c) {
			t.Errorf("model code in %s is not in the A6 list", id)
		}
	}
	real := RealMetricIDs(firstDesign, skus)
	if len(real) == 0 {
		t.Fatal("no real metric IDs")
	}
	for _, id := range real {
		name, labels := parseID(id)
		found := false
		for m := range model {
			mn, ml := parseID(m)
			if mn != name || !slices.Equal(keysOf(ml), keysOf(labels)) {
				continue
			}
			same := true
			for _, k := range []string{"box", "sku"} {
				same = same && ml[k] == labels[k]
			}
			found = found || same
		}
		if !found {
			t.Errorf("real metric %s has no model counterpart", id)
		}
		if o, ok := labels["outcome"]; ok && !slices.Contains(outcomes, o) {
			t.Errorf("%s: outcome outside the A6 list", id)
		}
		if c, ok := labels["code"]; ok && !slices.Contains(codes, c) {
			t.Errorf("%s: code outside the A6 list", id)
		}
	}
	for _, want := range []string{
		`requests_total{box="buyers",outcome="pending"}`, `requests_total{box="checkout",outcome="pending"}`,
		`requests_total{box="buyers",outcome="timeout"}`, `latency_ns{box="buyers"}`, `errors_total{box="checkout",code="40001"}`,
		`retries_total{box="checkout"}`, `pool_wait_ns{box="checkout"}`, `queue_depth{box="checkout"}`, `db_connections{box="pg"}`,
		`oversold_units{sku="` + skus[0] + `"}`,
	} {
		if !slices.Contains(real, want) {
			t.Errorf("RealMetricIDs lacks %s", want)
		}
	}
}

func TestBuildRequest(t *testing.T) {
	b, err := BuildRequest(json.RawMessage(`{"boxes":[],"links":[]}`), json.RawMessage(`{"skus":[]}`), "000000000000002a", 10000)
	if err != nil {
		t.Fatal(err)
	}
	var r struct {
		SchemaVersion int    `json:"schema_version"`
		Sim, Engine   string `json:"-"`
		Seed          string `json:"seed"`
		DurationMS    uint64 `json:"duration_ms"`
		Params        struct {
			Design   map[string]any `json:"design"`
			Scenario map[string]any `json:"scenario"`
		} `json:"params"`
		Options struct {
			BucketMS  uint32 `json:"bucket_ms"`
			MaxEvents uint64 `json:"max_events"`
		} `json:"options"`
	}
	if err := json.Unmarshal(b, &r); err != nil {
		t.Fatal(err)
	}
	if r.SchemaVersion != 1 || r.Seed != "000000000000002a" || r.DurationMS != 10000 || r.Options.BucketMS != 100 ||
		r.Options.MaxEvents != 50_000_000 || r.Params.Design["boxes"] == nil || r.Params.Scenario["skus"] == nil {
		t.Fatalf("request = %s", b)
	}
	if !strings.Contains(string(b), `"sim":"flashsale"`) || !strings.Contains(string(b), `"engine":"exact"`) {
		t.Fatalf("request = %s", b)
	}
	if _, err := BuildRequest(json.RawMessage(`{`), json.RawMessage(`{}`), "000000000000002a", 1); err == nil {
		t.Error("invalid design JSON was accepted")
	}
}

func TestUpdates(t *testing.T) {
	check := func(got json.RawMessage, want string) {
		t.Helper()
		if string(got) != want {
			t.Errorf("got %s, want %s", got, want)
		}
	}
	check(Progress(5, 2), `{"type":"progress","now_ns":5,"events_processed":2}`)
	check(Error("boom"), `{"type":"error","message":"boom"}`)
	check(Metrics([]engine.BucketSnapshot{{EndNs: 1}}), `{"type":"metrics","buckets":[{"start_ns":0,"end_ns":1,"counters":{},"gauges":{},"histograms":{}}]}`)
	if !strings.HasPrefix(string(Done(engine.RunSummary{Sim: "x"})), `{"type":"done","summary":{`) {
		t.Error("Done is not tagged")
	}
}

func TestRealMetricsKnowPostgresFailoverLoss(t *testing.T) {
	simFS, err := assets.Sim("flashsale")
	if err != nil {
		t.Fatal(err)
	}
	_, raw, err := flashsale.ResolveDesign(simFS, "4")
	if err != nil {
		t.Fatal(err)
	}
	const id = `failover_lost_writes_total{box="pg"}`
	plain, err := flashsale.ParseDesign(raw)
	if err != nil {
		t.Fatal(err)
	}
	if slices.Contains(RealMetricIDs(plain, nil), id) {
		t.Errorf("a store without replicas lists %s", id)
	}
	var d map[string]any
	if err := json.Unmarshal(raw, &d); err != nil {
		t.Fatal(err)
	}
	d["boxes"].([]any)[3].(map[string]any)["replication"] = map[string]any{"kind": "async", "replicas": 1, "lag": map[string]any{"kind": "constant", "ns": 1e8}}
	if raw, err = json.Marshal(d); err != nil {
		t.Fatal(err)
	}
	repl, err := flashsale.ParseDesign(raw)
	if err != nil {
		t.Fatal(err)
	}
	if !slices.Contains(RealMetricIDs(repl, nil), id) {
		t.Errorf("a replicated store lacks %s", id)
	}
}

// A zero-length or absurdly long run is refused by the engine with a message, never started.
func TestRunDurationBounds(t *testing.T) {
	e := testEngine(t)
	simFS, err := assets.Sim("flashsale")
	if err != nil {
		t.Fatal(err)
	}
	_, raw, err := flashsale.ResolveDesign(simFS, "1")
	if err != nil {
		t.Fatal(err)
	}
	scenario, err := flashsale.ResolveScenario(simFS, "")
	if err != nil {
		t.Fatal(err)
	}
	for _, ms := range []uint64{0, 1 << 62} {
		req, err := BuildRequest(raw, scenario, "000000000000002a", ms)
		if err == nil {
			_, _, err = e.Run(context.Background(), req)
		}
		if err == nil {
			t.Errorf("duration %d ms was accepted", ms)
			continue
		}
		t.Logf("duration %d ms: %v", ms, err)
		if !strings.Contains(err.Error(), "duration") {
			t.Errorf("duration %d ms: error %q does not name the duration", ms, err)
		}
	}
}
