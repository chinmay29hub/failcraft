package engine

import (
	"context"
	"encoding/json"
	"errors"
	"io/fs"
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/chinmay29hub/failcraft/cli/internal/assets"
)

// The WASI engine is compiled once: compiling takes a second or two.
var shared = sync.OnceValues(func() (*Engine, error) {
	wasm, err := assets.EngineWasm()
	if err != nil {
		return nil, err
	}
	return New(context.Background(), wasm)
})

func testEngine(t *testing.T) *Engine {
	t.Helper()
	e, err := shared()
	if err != nil {
		t.Fatal(err)
	}
	return e
}

func TestMain(m *testing.M) {
	code := m.Run()
	if e, err := shared(); err == nil {
		_ = e.Close(context.Background())
	}
	os.Exit(code)
}

const goldenDir = "../../../testdata/goldens"

func TestGoldensMatchViaWASI(t *testing.T) {
	e := testEngine(t)
	files, err := filepath.Glob(goldenDir + "/*.json")
	if err != nil || len(files) == 0 {
		t.Fatalf("no golden files: %v", err)
	}
	for _, f := range files {
		b, err := os.ReadFile(f) //nolint:gosec // golden files found by glob
		if err != nil {
			t.Fatal(err)
		}
		var file struct {
			Cases []struct {
				Name            string          `json:"name"`
				Request         json.RawMessage `json:"request"`
				ResultHash      string          `json:"result_hash"`
				OutputHash      string          `json:"output_hash"`
				EventsProcessed uint64          `json:"events_processed"`
			} `json:"cases"`
		}
		if err := json.Unmarshal(b, &file); err != nil {
			t.Fatal(err)
		}
		for _, c := range file.Cases {
			t.Run(filepath.Base(f)+"/"+c.Name, func(t *testing.T) {
				s, _, err := e.Run(context.Background(), c.Request)
				if err != nil {
					t.Fatal(err)
				}
				if s.ResultHash != c.ResultHash || s.OutputHash != c.OutputHash || s.EventsProcessed != c.EventsProcessed {
					t.Errorf("got %s %s %d, want %s %s %d", s.ResultHash, s.OutputHash, s.EventsProcessed,
						c.ResultHash, c.OutputHash, c.EventsProcessed)
				}
			})
		}
	}
}

func TestInfo(t *testing.T) {
	info, err := testEngine(t).Info(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	found := false
	for _, s := range info.Sims {
		found = found || s == "flashsale"
	}
	if info.ProtocolVersion != 1 || !found {
		t.Errorf("info = %+v, want protocol 1 and sim flashsale", info)
	}
}

func flashsaleRequest(t *testing.T, durationMS uint64) ([]byte, int) {
	t.Helper()
	sim, err := assets.Sim("flashsale")
	if err != nil {
		t.Fatal(err)
	}
	read := func(name string) json.RawMessage {
		b, err := fs.ReadFile(sim, name)
		if err != nil {
			t.Fatal(err)
		}
		return b
	}
	scenario := read("scenarios/alibaba-2012-mini.json")
	var sc struct {
		Buyers struct {
			Count int `json:"count"`
		} `json:"buyers"`
	}
	if err := json.Unmarshal(scenario, &sc); err != nil {
		t.Fatal(err)
	}
	params, err := json.Marshal(map[string]json.RawMessage{
		"design": read("presets/01-naive-rmw.json"), "scenario": scenario,
	})
	if err != nil {
		t.Fatal(err)
	}
	req, err := json.Marshal(RunRequest{
		SchemaVersion: 1, Sim: "flashsale", Engine: "exact", Seed: "000000000000002a",
		DurationMS: durationMS, Params: params,
	})
	if err != nil {
		t.Fatal(err)
	}
	return req, sc.Buyers.Count
}

func TestScheduleIsDeterministic(t *testing.T) {
	e := testEngine(t)
	req, buyers := flashsaleRequest(t, 10000)
	a, err := e.Schedule(context.Background(), req)
	if err != nil {
		t.Fatal(err)
	}
	b, err := e.Schedule(context.Background(), req)
	if err != nil {
		t.Fatal(err)
	}
	if !reflect.DeepEqual(a, b) {
		t.Error("two schedules of the same request differ")
	}
	if len(a.Plans) != buyers || a.TimeoutNs != 10_000_000_000 {
		t.Errorf("plans = %d (want %d), timeout_ns = %d", len(a.Plans), buyers, a.TimeoutNs)
	}
}

func TestEngineErrorsCarryMessage(t *testing.T) {
	err := testEngine(t).Validate(context.Background(), []byte("{"))
	if err == nil || !strings.Contains(err.Error(), "invalid request") {
		t.Errorf("err = %v, want it to contain %q", err, "invalid request")
	}
}

func TestValidateAcceptsAGoodRequest(t *testing.T) {
	req, _ := flashsaleRequest(t, 10000)
	if err := testEngine(t).Validate(context.Background(), req); err != nil {
		t.Error(err)
	}
}

func TestRealSummaryErrorsCarryMessage(t *testing.T) {
	req, _ := flashsaleRequest(t, 10000)
	var rr RunRequest
	if err := json.Unmarshal(req, &rr); err != nil {
		t.Fatal(err)
	}
	rr.Sim = "toy.single-queue"
	// nil slices must reach Rust as empty arrays, so the failure is about the sim, not decoding
	_, err := testEngine(t).RealSummary(context.Background(), RealRunInput{Request: rr})
	if err == nil || !strings.Contains(err.Error(), "sim toy.single-queue has no real mode") {
		t.Errorf("err = %v", err)
	}
}

func TestContextCancelStopsRun(t *testing.T) {
	// 1,000 buckets: inside MAX_BUCKETS, and far more events than 50 ms can step
	const req = `{"schema_version":1,"sim":"toy.single-queue","engine":"exact","seed":"000000000000002a",
		"duration_ms":100000000,"options":{"bucket_ms":100000},
		"params":{"arrival_rate_per_s":800,"service_rate_per_s":1000}}`
	ctx, cancel := context.WithTimeout(context.Background(), 50*time.Millisecond)
	defer cancel()
	start := time.Now()
	_, _, err := testEngine(t).Run(ctx, []byte(req))
	if !errors.Is(err, context.DeadlineExceeded) {
		t.Errorf("err = %v, want DeadlineExceeded", err)
	}
	if d := time.Since(start); d > 2*time.Second {
		t.Errorf("run stopped after %v, want under 2s", d)
	}
}

func TestRealSummaryJudgesTheFixture(t *testing.T) {
	b, err := os.ReadFile("../../../testdata/real/real-run-input.json")
	if err != nil {
		t.Fatal(err)
	}
	var in RealRunInput
	dec := json.NewDecoder(strings.NewReader(string(b)))
	dec.DisallowUnknownFields() // the Go mirrors must cover every Rust field
	if err := dec.Decode(&in); err != nil {
		t.Fatal(err)
	}
	s, err := testEngine(t).RealSummary(context.Background(), in)
	if err != nil {
		t.Fatal(err)
	}
	if s.Sim != "flashsale" || len(s.ResultHash) != 16 || len(s.OutputHash) != 16 {
		t.Errorf("summary = %+v", s)
	}
}

func TestEnvironmentKubernetesOmitted(t *testing.T) {
	b, err := json.Marshal(Environment{})
	if err != nil {
		t.Fatal(err)
	}
	if strings.Contains(string(b), "kubernetes") {
		t.Fatalf("nil Kubernetes must be omitted: %s", b)
	}

	want := Environment{Kubernetes: &KubeEnvironment{
		KindVersion: "v0.33.0", NodeImage: "kindest/node:v1.34.0", ServerVersion: "v1.34.0",
		Nodes: 3, Profile: "standard", Addons: map[string]string{"ingress-nginx": "4.12.0"},
	}}
	b, err = json.Marshal(want)
	if err != nil {
		t.Fatal(err)
	}
	var raw struct {
		Kubernetes map[string]json.RawMessage `json:"kubernetes"`
	}
	if err := json.Unmarshal(b, &raw); err != nil {
		t.Fatal(err)
	}
	for _, k := range []string{"kind_version", "node_image", "server_version", "nodes", "profile", "addons"} {
		if _, ok := raw.Kubernetes[k]; !ok {
			t.Errorf("missing key %q in %s", k, b)
		}
	}
	var got Environment
	if err := json.Unmarshal(b, &got); err != nil {
		t.Fatal(err)
	}
	if !reflect.DeepEqual(got, want) {
		t.Fatalf("round trip: got %+v want %+v", got.Kubernetes, want.Kubernetes)
	}
}

func TestRunFileDecodesCalibrationFields(t *testing.T) {
	base := `{"schema_version":1,"mode":"real","request":{"schema_version":1,"sim":"flashsale","engine":"exact","seed":"000000000000002a","duration_ms":1000,"params":{}},"summary":{"engine_version":"test","sim":"flashsale","seed":"000000000000002a","end_time_ns":1000000000,"events_processed":1,"truncated":false,"result_hash":"result","output_hash":"output","sim_summary":{}},"buckets":[]}`
	fields := `,"profile":{"id":"published","name":"Published defaults","source":"published","created":"2026-11-29T00:00:00Z"},"predictions":[{"engine":"exact","engine_version":"test","result_hash":"prediction","metrics":[{"metric":"orders_confirmed","predicted":12,"measured":10,"accuracy":0.83}]}]}`
	for _, raw := range []string{base, strings.TrimSuffix(base, "}") + fields} {
		decoder := json.NewDecoder(strings.NewReader(raw))
		decoder.DisallowUnknownFields()
		var run RunFile
		if err := decoder.Decode(&run); err != nil {
			t.Fatal(err)
		}
		out, err := json.Marshal(run)
		if err != nil {
			t.Fatal(err)
		}
		var from, to map[string]any
		if err := json.Unmarshal([]byte(raw), &from); err != nil {
			t.Fatal(err)
		}
		if err := json.Unmarshal(out, &to); err != nil {
			t.Fatal(err)
		}
		if !reflect.DeepEqual(from, to) {
			t.Fatalf("run file changed on round trip: %s", out)
		}
	}
}
