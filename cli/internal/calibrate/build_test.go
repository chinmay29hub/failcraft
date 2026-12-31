package calibrate

import (
	"reflect"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/chinmay29hub/failcraft/cli/internal/engine"
)

func TestPlan(t *testing.T) {
	warmups, runs := Plan(true, true, true)
	if want := []Step{{"stmt", 1, 20}, {"commit", 1, 20}, {"conditional_update", 1, 20}, {"lock_hold", 1, 20}, {"fakepay_overhead", 1, 20}, {"http_hop", 1, 20}}; !slices.Equal(warmups, want) {
		t.Fatalf("quick warmups = %+v, want %+v", warmups, want)
	}
	if want := []Step{{"stmt", 1, 200}, {"commit", 1, 200}, {"conditional_update", 1, 200}, {"conditional_update", 8, 200},
		{"conditional_update", 32, 200}, {"lock_hold", 1, 200}, {"fakepay_overhead", 1, 200}, {"http_hop", 1, 200}}; !slices.Equal(runs, want) {
		t.Fatalf("quick runs = %+v, want %+v", runs, want)
	}
	warmups, runs = Plan(false, false, false)
	if want := []Step{{"stmt", 1, 100}, {"commit", 1, 100}, {"conditional_update", 1, 100}, {"lock_hold", 1, 100}}; !slices.Equal(warmups, want) {
		t.Fatalf("full warmups = %+v, want %+v", warmups, want)
	}
	if want := []Step{{"stmt", 1, 2000}, {"commit", 1, 2000}, {"conditional_update", 1, 1000}, {"conditional_update", 2, 1000},
		{"conditional_update", 4, 1000}, {"conditional_update", 8, 1000}, {"conditional_update", 16, 1000},
		{"conditional_update", 32, 1000}, {"lock_hold", 1, 1000}}; !slices.Equal(runs, want) {
		t.Fatalf("full runs = %+v, want %+v", runs, want)
	}
}

func TestBuildProfile(t *testing.T) {
	now := time.Date(2026, time.December, 1, 3, 0, 0, 0, time.UTC)
	ms := []Measurement{
		{Metric: "stmt_ns", Concurrency: 1, Latency: engine.HistSummary{Count: 20, P50Ns: 11, P99Ns: 11}},
		{Metric: "lock_hold_ns", Concurrency: 4, Latency: engine.HistSummary{Count: 21}},
		{Metric: "commit_ns", Concurrency: 1, Latency: engine.HistSummary{Count: 22, P50Ns: 12, P99Ns: 12}},
		{Metric: "conditional_update_ns", Concurrency: 8, Latency: engine.HistSummary{Count: 5, P50Ns: 900, P99Ns: 900}},
		{Metric: "conditional_update_ns", Concurrency: 1, Latency: engine.HistSummary{Count: 5, P50Ns: 5, P99Ns: 5}},
	}
	env := engine.Environment{DockerCPUs: 8, HostOS: "darwin", HostArch: "arm64"}
	p, err := Build(ms, env, now, "")
	if err != nil {
		t.Fatal(err)
	}
	if err := Validate(p); err != nil {
		t.Fatal(err)
	}
	if p.ID != "cal-20261201t030000z" || p.Created != "2026-12-01T03:00:00Z" || p.Source != "calibrated" ||
		p.Name != "Calibrated on darwin/arm64, 8 CPUs, 2026-12-01" ||
		!reflect.DeepEqual(p.Machine, &env) || !reflect.DeepEqual(p.Measurements, ms) || len(p.Components) != 1 {
		t.Fatalf("unexpected profile: %+v", p)
	}
	c := p.Components[0]
	if c.CPUCoresCap == nil || *c.CPUCoresCap != 8 || string(c.StmtTime) != `{"kind":"constant","ns":11}` ||
		string(c.CommitTime) != `{"kind":"constant","ns":12}` || !strings.Contains(c.Method, "stmt c=1 n=20, commit c=1 n=22") {
		t.Fatalf("unexpected component: %+v", c)
	}
	env.OwnPostgres = "17.2"
	own, err := Build(ms, env, now, "")
	if err != nil || own.Components[0].CPUCoresCap != nil || !strings.Contains(own.Name, "Postgres 17.2") {
		t.Fatalf("own Postgres profile: %+v, %v", own, err)
	}
	named, err := Build(ms, env, now, "Dev")
	if err != nil || named.Name != "Dev" {
		t.Fatalf("custom name = %q, %v", named.Name, err)
	}
	if p.HTTPHopNS != nil {
		t.Fatalf("no hop measurement, http_hop_ns = %d", *p.HTTPHopNS)
	}
	hop := Measurement{Component: "http", Metric: "hop_ns", Concurrency: 1, Latency: engine.HistSummary{Count: 30, P50Ns: 450_000, P99Ns: 2_000_000}}
	withHop, err := Build(append(slices.Clone(ms), hop), env, now, "")
	if err != nil || withHop.HTTPHopNS == nil || *withHop.HTTPHopNS != 450_000 ||
		!strings.Contains(withHop.Components[0].Method, "http_hop_ns: p50 of n=30 sequential GET /healthz") {
		t.Fatalf("hop profile: %+v, %v", withHop, err)
	}
	if _, err := Build(ms[:2], env, now, ""); err == nil || err.Error() != "profile needs the stmt_ns and commit_ns measurements" {
		t.Fatalf("missing commit error = %v", err)
	}
}
