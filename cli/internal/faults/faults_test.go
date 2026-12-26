package faults

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"os"
	"slices"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/chinmay29hub/failcraft/cli/internal/docker"
	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
)

type call struct {
	at   time.Duration
	argv string
}

// fakeDocker records `docker` argv with the time since start.
type fakeDocker struct {
	mu    sync.Mutex
	start time.Time
	calls []call
}

func (f *fakeDocker) exec(_ context.Context, _ io.Writer, args ...string) ([]byte, error) {
	f.mu.Lock()
	defer f.mu.Unlock()
	f.calls = append(f.calls, call{time.Since(f.start), strings.Join(args, " ")})
	return nil, nil
}

func (f *fakeDocker) find(t *testing.T, sub string) call {
	t.Helper()
	f.mu.Lock()
	defer f.mu.Unlock()
	for _, c := range f.calls {
		if strings.Contains(c.argv, sub) {
			return c
		}
	}
	t.Fatalf("no call contains %q in %v", sub, f.calls)
	return call{}
}

func ns(v uint64) time.Duration { return time.Duration(v) } //nolint:gosec // test values are small

func near(t *testing.T, what string, got, want time.Duration) {
	t.Helper()
	if d := got - want; d < -40*time.Millisecond || d > 40*time.Millisecond {
		t.Errorf("%s at %s, want %s ±40ms", what, got, want)
	}
}

var pgTargets = map[string]Target{
	"stock_store":      {Proxies: []string{"stock_store-pg"}, Services: []string{"pg"}},
	"payment_provider": {Proxies: []string{"payment_provider-pay"}, Services: []string{"pay"}},
}

func newExec(t *testing.T) (*Executor, *fakeDocker, func() []rec) {
	t.Helper()
	tx, got := recorder(t, 200, "{}")
	fd := &fakeDocker{}
	return &Executor{Toxi: tx, Docker: docker.Client{Exec: fd.exec}, Project: "p", Targets: pgTargets}, fd, got
}

func TestPauseAppliesAndReverts(t *testing.T) {
	x, fd, _ := newExec(t)
	t0 := time.Now()
	fd.start = t0
	got := x.Run(t.Context(), t0, []Fault{{AtMS: 50, Role: "stock_store", Kind: "pause", DurationMS: 100}})
	if len(got) != 2 {
		t.Fatalf("applied = %+v", got)
	}
	for _, a := range got {
		if a.Error != "" || a.Role != "stock_store" {
			t.Errorf("entry %+v", a)
		}
	}
	if got[0].Kind != "pause" || got[1].Kind != "unpause" {
		t.Errorf("kinds %q, %q", got[0].Kind, got[1].Kind)
	}
	near(t, "pause", fd.find(t, "compose -p p pause pg").at, 50*time.Millisecond)
	near(t, "unpause", fd.find(t, "compose -p p unpause pg").at, 150*time.Millisecond)
	near(t, "entry 0", ns(got[0].AtNs), 50*time.Millisecond)
	near(t, "entry 1", ns(got[1].AtNs), 150*time.Millisecond)
}

func TestCancelRevertsOutstanding(t *testing.T) {
	x, fd, _ := newExec(t)
	t0 := time.Now()
	fd.start = t0
	ctx, cancel := context.WithTimeout(t.Context(), 80*time.Millisecond)
	defer cancel()
	got := x.Run(ctx, t0, []Fault{{AtMS: 50, Role: "stock_store", Kind: "pause", DurationMS: 5000}})
	near(t, "Run returned", time.Since(t0), 80*time.Millisecond)
	near(t, "unpause", fd.find(t, "unpause pg").at, 80*time.Millisecond)
	if len(got) != 2 || got[1].Kind != "unpause" || got[1].Error != "" {
		t.Fatalf("applied = %+v", got)
	}
}

func TestCancelBeforeApplyDoesNothing(t *testing.T) {
	x, fd, _ := newExec(t)
	ctx, cancel := context.WithTimeout(t.Context(), 20*time.Millisecond)
	defer cancel()
	got := x.Run(ctx, time.Now(), []Fault{{AtMS: 5000, Role: "stock_store", Kind: "pause", DurationMS: 100}})
	if len(got) != 0 || len(fd.calls) != 0 {
		t.Fatalf("applied %+v, calls %+v", got, fd.calls)
	}
}

type failoverStock struct {
	calls *[]string
}

func (s *failoverStock) Fence(context.Context) error {
	*s.calls = append(*s.calls, "redirect stock route")
	return nil
}

func (s *failoverStock) Values(_ context.Context, _ []string) (map[string]int64, error) {
	*s.calls = append(*s.calls, "read primary")
	return map[string]int64{"sku-a": 6, "sku-b": 5}, nil
}

func (s *failoverStock) PromoteFirst(context.Context, []string) (map[string]int64, error) {
	*s.calls = append(*s.calls, "promote replica", "read replica")
	return map[string]int64{"sku-a": 9, "sku-b": 2}, nil
}

func TestFailoverSequence(t *testing.T) {
	ctx, cancel := context.WithTimeout(t.Context(), time.Second)
	defer cancel()
	var calls []string
	var metric string
	var lost uint64
	x := Executor{
		Project: "p", Valkey: &failoverStock{calls: &calls}, SKUs: []string{"sku-a", "sku-b"},
		Targets: map[string]Target{"stock_store": {ReplicatedValkey: "kv"}},
		Docker: docker.Client{Exec: func(_ context.Context, _ io.Writer, args ...string) ([]byte, error) {
			calls = append(calls, strings.Join(args, " "))
			return nil, nil
		}},
		Counter: func(id string, n uint64) {
			metric, lost = id, n
			cancel() // the driver cancels its faults at the end of the load
		},
	}
	got := x.Run(ctx, time.Now(), []Fault{{Role: "stock_store", Kind: "failover"}})
	want := []string{"redirect stock route", "read primary", "compose -p p kill -s SIGKILL kv", "promote replica", "read replica", "compose -p p start kv"}
	if !slices.Equal(calls, want) {
		t.Errorf("calls = %v, want %v", calls, want)
	}
	if metric != `failover_lost_writes_total{box="kv"}` || lost != 3 {
		t.Errorf("counter %s = %d, want three lost writes for kv", metric, lost)
	}
	if len(got) != 2 || got[0].Kind != "failover" || got[1].Kind != "start" || got[0].Error != "" || got[1].Error != "" {
		t.Errorf("applied: %+v", got)
	}
}

func TestKindsApplyAndRevert(t *testing.T) {
	x, fd, got := newExec(t)
	applied := x.Run(t.Context(), time.Now(), []Fault{
		{AtMS: 0, Role: "stock_store", Kind: "latency", DurationMS: 20, LatencyMS: 300, JitterMS: 10},
		{AtMS: 0, Role: "payment_provider", Kind: "down", DurationMS: 20},
		{AtMS: 0, Role: "stock_store", Kind: "kill", DurationMS: 20},
		{AtMS: 0, Role: "payment_provider", Kind: "kill"},
		{AtMS: 0, Role: "stock_store", Kind: "restart"},
	})
	for _, a := range applied {
		if a.Error != "" {
			t.Errorf("%+v", a)
		}
	}
	var kinds []string
	for _, a := range applied {
		kinds = append(kinds, a.Role+":"+a.Kind)
	}
	slices.Sort(kinds)
	wantKinds := []string{
		"payment_provider:down", "payment_provider:kill", "payment_provider:up",
		"stock_store:kill", "stock_store:latency", "stock_store:latency_end", "stock_store:restart", "stock_store:start",
	}
	if !slices.Equal(kinds, wantKinds) {
		t.Errorf("kinds\n got %v\nwant %v", kinds, wantKinds)
	}
	var paths []string
	for _, r := range got() {
		paths = append(paths, r.Method+" "+r.Path)
	}
	for _, w := range []string{"POST /proxies/stock_store-pg/toxics", "POST /proxies/payment_provider-pay"} {
		if !slices.Contains(paths, w) {
			t.Errorf("missing request %q in %v", w, paths)
		}
	}
	if !slices.ContainsFunc(paths, func(p string) bool { return strings.HasPrefix(p, "DELETE /proxies/stock_store-pg/toxics/") }) {
		t.Errorf("latency was not removed: %v", paths)
	}
	fd.find(t, "compose -p p kill -s SIGKILL pg")
	fd.find(t, "compose -p p kill -s SIGKILL pay")
	fd.find(t, "compose -p p start pg")
	for _, c := range fd.calls { // kill without a duration stays down until Cleanup
		if strings.Contains(c.argv, "start pay") {
			t.Errorf("pay was started again before Cleanup: %v", fd.calls)
		}
	}
}

func TestApplyErrorIsRecordedAndNotReverted(t *testing.T) {
	x, _, _ := newExec(t)
	x.Toxi = &Toxiproxy{Base: "http://127.0.0.1:1", HTTP: x.Toxi.HTTP}
	got := x.Run(t.Context(), time.Now(), []Fault{{Role: "stock_store", Kind: "latency", DurationMS: 10, LatencyMS: 5}})
	if len(got) != 1 || got[0].Error == "" || got[0].Kind != "latency" {
		t.Fatalf("applied = %+v", got)
	}
}

func TestCleanup(t *testing.T) {
	x, fd, got := newExec(t)
	if err := x.Cleanup(t.Context()); err != nil {
		t.Fatal(err)
	}
	if rs := got(); len(rs) != 1 || rs[0].Method != "POST" || rs[0].Path != "/reset" {
		t.Errorf("requests %+v", rs)
	}
	fd.find(t, "compose -p p unpause pay")
	fd.find(t, "compose -p p unpause pg")
	fd.find(t, "compose -p p start pay pg")
}

func TestValidate(t *testing.T) {
	ok := Fault{Role: "stock_store", Kind: "pause", DurationMS: 100}
	for _, c := range []struct {
		name string
		fs   []Fault
		want string
	}{
		{"unknown role", []Fault{{Role: "cache", Kind: "pause", DurationMS: 1}}, "fault 0: role cache has no real-mode target"},
		{"latency without latency_ms", []Fault{ok, {Role: "stock_store", Kind: "latency", DurationMS: 5}}, "fault 1: latency needs latency_ms > 0"},
		{"latency without duration", []Fault{{Role: "stock_store", Kind: "latency", LatencyMS: 5}}, "fault 0: latency needs duration_ms > 0"},
		{"pause without duration", []Fault{{Role: "stock_store", Kind: "pause"}}, "fault 0: pause needs duration_ms > 0"},
		{"down without duration", []Fault{{Role: "payment_provider", Kind: "down"}}, "fault 0: down needs duration_ms > 0"},
		{"unknown kind", []Fault{{Role: "stock_store", Kind: "melt", DurationMS: 1}}, "fault 0: unknown kind melt"},
		{"partition on docker", []Fault{{Role: "stock_store", Kind: "partition", DurationMS: 1}}, "fault 0: kind partition needs --target k8s"},
		{"too long", []Fault{{AtMS: maxMS + 1, Role: "stock_store", Kind: "kill"}}, "fault 0: at_ms"},
		{"101 faults", slices.Repeat([]Fault{ok}, 101), "at most 100"},
	} {
		err := Validate(c.fs, pgTargets, Capabilities{})
		if err == nil || !strings.Contains(err.Error(), c.want) {
			t.Errorf("%s: err = %v, want %q", c.name, err, c.want)
		}
	}
	good := []Fault{ok, {Role: "payment_provider", Kind: "kill"}, {Role: "stock_store", Kind: "restart"},
		{Role: "stock_store", Kind: "latency", DurationMS: 1, LatencyMS: 1}, {Role: "stock_store", Kind: "down", DurationMS: 1}}
	if err := Validate(good, pgTargets, Capabilities{}); err != nil {
		t.Errorf("good faults: %v", err)
	}
	if err := Validate(slices.Repeat([]Fault{ok}, 100), pgTargets, Capabilities{}); err != nil {
		t.Errorf("100 faults: %v", err)
	}
}

func TestTargetsFor(t *testing.T) {
	_, raw, err := flashsale.ResolveDesign(os.DirFS("../../../testdata/flashsale"), "1")
	if err != nil {
		t.Fatal(err)
	}
	d, err := flashsale.ParseDesign(raw)
	if err != nil {
		t.Fatal(err)
	}
	got := TargetsFor(d, false)
	if len(got) != 2 {
		t.Fatalf("targets %+v", got)
	}
	for role, want := range map[string]Target{
		"stock_store":      {Proxies: []string{"stock_store-pg"}, Services: []string{"pg"}},
		"payment_provider": {Proxies: []string{"payment_provider-pay"}, Services: []string{"pay"}},
	} {
		if !slices.Equal(got[role].Proxies, want.Proxies) || !slices.Equal(got[role].Services, want.Services) {
			t.Errorf("%s = %+v, want %+v", role, got[role], want)
		}
	}
}

func TestFromScenario(t *testing.T) {
	fs, err := FromScenario([]byte(`{"buyers":{"count":1}}`))
	if err != nil || fs != nil {
		t.Fatalf("missing faults = %+v, %v", fs, err)
	}
	const pause = `{"at_ms":500,"target":"stock_store","kind":{"kind":"pause","duration_ms":1000}}`
	const latency = `{"at_ms":1500,"target":"payment_provider","kind":{"kind":"latency","duration_ms":300,"latency_ms":20,"jitter_ms":2}}`
	const restart = `{"at_ms":2000,"target":"stock_store","kind":{"kind":"restart","duration_ms":500}}`
	const failover = `{"at_ms":900,"target":"stock_store","kind":{"kind":"failover"}}`
	const partition = `{"at_ms":300,"target":"stock_store","kind":{"kind":"partition","duration_ms":700}}`
	fs, err = FromScenario([]byte(`{"faults":[` + pause + "," + latency + "," + restart + "," + failover + "," + partition + `]}`))
	want := []Fault{
		{AtMS: 500, Role: "stock_store", Kind: "pause", DurationMS: 1000},
		{AtMS: 1500, Role: "payment_provider", Kind: "latency", DurationMS: 300, LatencyMS: 20, JitterMS: 2},
		{AtMS: 2000, Role: "stock_store", Kind: "restart", DurationMS: 500},
		{AtMS: 900, Role: "stock_store", Kind: "failover"},
		{AtMS: 300, Role: "stock_store", Kind: "partition", DurationMS: 700},
	}
	if err != nil || !slices.Equal(fs, want) {
		t.Fatalf("FromScenario = %+v, %v; want %+v", fs, err, want)
	}
	for _, tc := range []struct{ name, list, want string }{
		{"failover duration", `[{"at_ms":900,"target":"stock_store","kind":{"kind":"failover","duration_ms":5}}]`,
			`fault 0: json: unknown field "duration_ms"`},
		{"unknown param", `[{"at_ms":1,"target":"stock_store","kind":{"kind":"pause","duration_ms":1,"loss_pct":2}}]`,
			`fault 0: json: unknown field "loss_pct"`},
		{"flat kind", `[{"at_ms":1,"target":"stock_store","kind":"kill"}]`, "fault 0:"},
		{"missing timestamp", `[{"target":"stock_store","kind":{"kind":"kill"}}]`, "fault 0: expected at_ms"},
		{"wrong type", `{}`, "scenario.faults:"},
		{"null list", `null`, "scenario.faults: expected an array"},
		{"too many", "[" + strings.Repeat(pause+",", maxFaults) + pause + "]", "at most 100 faults"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			if _, err := FromScenario([]byte(`{"faults":` + tc.list + "}")); err == nil || !strings.Contains(err.Error(), tc.want) {
				t.Fatalf("error = %v, want %q", err, tc.want)
			}
		})
	}
}

func TestCleanupIgnoresNotPaused(t *testing.T) {
	x, _, _ := newExec(t)
	x.Docker = docker.Client{Exec: func(_ context.Context, _ io.Writer, args ...string) ([]byte, error) {
		if slices.Contains(args, "unpause") {
			return nil, errors.New("Error response from daemon: Container abc is not paused")
		}
		return nil, nil
	}}
	if err := x.Cleanup(t.Context()); err != nil {
		t.Fatalf("Cleanup = %v", err)
	}
	x.Docker = docker.Client{Exec: func(context.Context, io.Writer, ...string) ([]byte, error) { return nil, errors.New("daemon down") }}
	if err := x.Cleanup(t.Context()); err == nil {
		t.Fatal("Cleanup hid a real error")
	}
}

func loadPreset1(t *testing.T) flashsale.Design {
	t.Helper()
	_, raw, err := flashsale.ResolveDesign(os.DirFS("../../../testdata/flashsale"), "1")
	if err != nil {
		t.Fatal(err)
	}
	d, err := flashsale.ParseDesign(raw)
	if err != nil {
		t.Fatal(err)
	}
	return d
}

func TestTargetsForOwnStore(t *testing.T) {
	got := TargetsFor(loadPreset1(t), true)
	if s := got["stock_store"]; !slices.Equal(s.Proxies, []string{"stock_store-pg"}) || s.Services != nil {
		t.Errorf("stock_store = %+v, want proxies [stock_store-pg] and no services", s)
	}
	if p := got["payment_provider"]; !slices.Equal(p.Proxies, []string{"payment_provider-pay"}) || !slices.Equal(p.Services, []string{"pay"}) {
		t.Errorf("payment_provider = %+v", p)
	}
}

func TestValidateRefusesContainerFaultsOnOwnStore(t *testing.T) {
	own := TargetsFor(loadPreset1(t), true)
	for _, kind := range []string{"pause", "kill", "restart"} {
		err := Validate([]Fault{{Role: "stock_store", Kind: kind, DurationMS: 1}}, own, Capabilities{})
		want := "fault 0: kind " + kind + " needs a container; the stock_store is your own Postgres (use latency or down)"
		if err == nil || err.Error() != want {
			t.Errorf("%s: err = %v, want %q", kind, err, want)
		}
	}
	good := []Fault{{Role: "stock_store", Kind: "latency", DurationMS: 1, LatencyMS: 1}, {Role: "stock_store", Kind: "down", DurationMS: 1},
		{Role: "payment_provider", Kind: "pause", DurationMS: 1}}
	if err := Validate(good, own, Capabilities{}); err != nil {
		t.Errorf("latency, down and a payment pause: %v", err)
	}
}

func TestValidateFailoverTarget(t *testing.T) {
	fault := []Fault{{Role: "stock_store", Kind: "failover"}}
	store := os.DirFS("../../../testdata/flashsale")
	for _, preset := range []string{"4", "8"} {
		_, raw, err := flashsale.ResolveDesign(store, preset)
		if err != nil {
			t.Fatal(err)
		}
		d, err := flashsale.ParseDesign(raw)
		if err != nil {
			t.Fatal(err)
		}
		err = Validate(fault, TargetsFor(d, false), Capabilities{})
		if preset == "8" && err != nil {
			t.Errorf("replicated Valkey: %v", err)
		}
		if preset == "4" && (err == nil || !strings.Contains(err.Error(), "failover needs a replicated cache_kv or postgres on role stock_store")) {
			t.Errorf("Postgres: %v", err)
		}
	}
}

// A failover on a replicated Postgres stock store (Patroni on Docker, CloudNativePG on k8s) passes run's
// fault validation; without replicas it is refused.
func TestValidateFailoverReplicatedPostgres(t *testing.T) {
	fault := []Fault{{Role: "stock_store", Kind: "failover"}}
	_, raw, err := flashsale.ResolveDesign(os.DirFS("../../../testdata/flashsale"), "4")
	if err != nil {
		t.Fatal(err)
	}
	for _, kind := range []string{"async", "sync", "none"} {
		var d map[string]any
		if err := json.Unmarshal(raw, &d); err != nil {
			t.Fatal(err)
		}
		pg := d["boxes"].([]any)[3].(map[string]any)
		pg["replication"] = map[string]any{"kind": kind, "replicas": 2, "lag": map[string]any{"kind": "constant", "ns": 1000000}}
		b, _ := json.Marshal(d)
		design, err := flashsale.ParseDesign(b)
		if err != nil {
			t.Fatal(err)
		}
		for _, caps := range []Capabilities{{}, {Kube: true}} {
			err := Validate(fault, TargetsFor(design, false), caps)
			if kind == "none" && (err == nil || !strings.Contains(err.Error(), "failover needs a replicated cache_kv or postgres")) {
				t.Errorf("%s kube=%v: %v", kind, caps.Kube, err)
			}
			if kind != "none" && err != nil {
				t.Errorf("%s kube=%v: %v", kind, caps.Kube, err)
			}
		}
	}
}
