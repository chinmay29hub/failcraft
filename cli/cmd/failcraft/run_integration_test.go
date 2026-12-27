//go:build integration

package main

import (
	"bufio"
	"bytes"
	"compress/gzip"
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/jackc/pgx/v5"

	"github.com/chinmay29hub/failcraft/cli/internal/assets"
	"github.com/chinmay29hub/failcraft/cli/internal/docker"
	"github.com/chinmay29hub/failcraft/cli/internal/engine"
	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
	"github.com/chinmay29hub/failcraft/cli/internal/loadgen"
	realrun "github.com/chinmay29hub/failcraft/cli/internal/run"
	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

// upPreset04 brings preset 04 (idempotency on, conditional update) up under a private project and tears it
// down, data included, when the test ends.
func upPreset04(t *testing.T) (*app, *bytes.Buffer, *bytes.Buffer, string) {
	t.Helper()
	return upDesign(t, "4")
}

// upDesign brings a design (a preset number or a design file) up like upPreset04.
func upDesign(t *testing.T, design string) (*app, *bytes.Buffer, *bytes.Buffer, string) {
	t.Helper()
	if _, err := docker.SystemExec(t.Context(), nil, "info", "--format", "{{.ServerVersion}}"); err != nil {
		t.Skipf("docker is not available: %v", err)
	}
	home := t.TempDir()
	t.Setenv("FAILCRAFT_HOME", home)
	t.Setenv("FAILCRAFT_PROJECT", "failcraft-it-run")
	t.Cleanup(func() {
		a, _, _ := realApp()
		_ = a.docker.ComposeDown(context.Background(), "failcraft-it-run", true)
	})
	a, out, errOut := realApp()
	if code := run([]string{"up", "flashsale", "--design", design, "--yes", "--no-ui"}, a); code != 0 {
		t.Fatalf("up: exit %d\nstdout:\n%s\nstderr:\n%s", code, out, errOut)
	}
	out.Reset()
	errOut.Reset()
	return a, out, errOut, home
}

// runJSON runs `failcraft run --json` and decodes the run file it prints.
func runJSON(t *testing.T, a *app, out, errOut *bytes.Buffer, extra ...string) (rf struct {
	Summary struct {
		SimSummary struct {
			Checks []struct{ ID, Status string } `json:"checks"`
		} `json:"sim_summary"`
	} `json:"summary"`
	Buckets []struct {
		Counters map[string]uint64  `json:"counters"`
		Gauges   map[string]float64 `json:"gauges"`
	} `json:"buckets"`
	LedgerSummary struct {
		Planned uint64 `json:"planned"`
	} `json:"ledger_summary"`
	Profile     *engine.ProfileRef  `json:"profile"`
	Predictions []engine.Prediction `json:"predictions"`
}) {
	t.Helper()
	out.Reset()
	errOut.Reset()
	args := append([]string{"run", "--json", "--duration-ms", "3000", "--seed", "2a", "--max-lag", "500ms"}, extra...)
	if code := run(args, a); code != 0 {
		t.Fatalf("run: exit %d\nstderr:\n%s", code, errOut)
	}
	if err := json.Unmarshal(out.Bytes(), &rf); err != nil {
		t.Fatalf("stdout is not a run file: %v\n%.500s", err, out)
	}
	return rf
}

// reliablePayDesign is a preset whose payment provider (the box of kind "payment") never fails. A decline
// releases stock, and a buyer who already got sold_out does not come back, so with failures the number of
// confirmed orders depends on timing; without them every unit sells.
func reliablePayDesign(t *testing.T, preset string) string {
	t.Helper()
	return paymentDesign(t, preset, map[string]any{"fail_prob": 0})
}

func paymentDesign(t *testing.T, preset string, payment map[string]any) string {
	t.Helper()
	simFS, err := assets.Sim("flashsale")
	if err != nil {
		t.Fatal(err)
	}
	_, design, err := flashsale.ResolveDesign(simFS, preset)
	if err != nil {
		t.Fatal(err)
	}
	var d struct {
		Boxes []struct{ Kind string } `json:"boxes"`
	}
	if err := json.Unmarshal(design, &d); err != nil {
		t.Fatal(err)
	}
	i := slices.IndexFunc(d.Boxes, func(b struct{ Kind string }) bool { return b.Kind == "payment" })
	if i < 0 {
		t.Fatalf("preset %s has no payment box", preset)
	}
	path := filepath.Join(t.TempDir(), "design.json")
	if err := os.WriteFile(path, patchJSON(t, design, payment, "boxes", i), 0o600); err != nil {
		t.Fatal(err)
	}
	return path
}

func TestRunTwiceStartsClean(t *testing.T) {
	a, out, errOut, _ := upDesign(t, reliablePayDesign(t, "4"))
	var planned, confirmedTotal [2]uint64
	for i := range 2 {
		rf := runJSON(t, a, out, errOut)
		if rf.Profile == nil || rf.Profile.ID != "published" || len(rf.Predictions) == 0 || !strings.Contains(errOut.String(), "prediction profile:") {
			t.Fatalf("run %d: profile %+v, predictions %+v, stderr %s", i+1, rf.Profile, rf.Predictions, errOut)
		}
		planned[i] = rf.LedgerSummary.Planned
		var conns float64 // sessions named failcraft-checkout (D5)
		for _, b := range rf.Buckets {
			conns = max(conns, b.Gauges[`db_connections{box="pg"}`])
			for id, n := range b.Counters {
				if strings.HasPrefix(id, "orders_confirmed_total{") {
					confirmedTotal[i] += n
				}
			}
		}
		for _, c := range rf.Summary.SimSummary.Checks {
			if c.ID == "oversold" && c.Status != "pass" {
				t.Errorf("run %d: oversold is %s", i+1, c.Status)
			}
		}
		if conns == 0 {
			t.Errorf("run %d: db_connections is 0 in every bucket", i+1)
		}
	}
	if planned[0] == 0 || planned[0] != planned[1] {
		t.Errorf("planned: %v", planned)
	}
	// Stale idempotency keys or fakepay entries would replay run 1 and confirm nothing new in run 2. With no
	// payment failures every unit of stock sells, so both runs confirm exactly the same number.
	if confirmedTotal[0] == 0 || confirmedTotal[0] != confirmedTotal[1] {
		t.Errorf("orders confirmed: %v", confirmedTotal)
	}
}

func TestRealRunCarriesPredictions(t *testing.T) {
	a, _, _, home := upDesign(t, "1")
	deps, st, closeDB, err := a.stackDeps(t.Context(), "flashsale")
	if err != nil {
		t.Fatal(err)
	}
	defer closeDB()
	simFS, err := assets.Sim("flashsale")
	if err != nil {
		t.Fatal(err)
	}
	profile, err := loadPredictionProfile(simFS, home, "published")
	if err != nil {
		t.Fatal(err)
	}
	scenario, err := flashsale.ResolveScenario(simFS, "")
	if err != nil {
		t.Fatal(err)
	}
	req, err := realrun.BuildRequest(st.Design, scenario, "000000000000002a", 3000)
	if err != nil {
		t.Fatal(err)
	}
	var updates []string
	var payload struct {
		Profile     engine.ProfileRef
		Predictions []engine.Prediction
	}
	pub := func(batch []json.RawMessage) {
		for _, raw := range batch {
			var detail struct{ Type string }
			if err := json.Unmarshal(raw, &detail); err != nil {
				t.Error(err)
				continue
			}
			updates = append(updates, detail.Type)
			if detail.Type == "prediction" {
				if err := json.Unmarshal(raw, &payload); err != nil {
					t.Error(err)
				}
			}
		}
	}
	rf, _, err := realrun.Execute(t.Context(), deps, realrun.Options{
		Request: req, Profile: &profile, Gen: loadgen.Config{MaxLag: 500 * time.Millisecond},
	}, pub)
	if err != nil {
		t.Fatal(err)
	}
	if rf.Profile == nil || rf.Profile.ID != "published" || len(rf.Predictions) == 0 ||
		rf.Predictions[0].Engine != "exact" || len(rf.Predictions[0].Metrics) < 5 {
		t.Fatalf("profile %+v, predictions %+v", rf.Profile, rf.Predictions)
	}
	if len(updates) < 2 || !slices.Equal(updates[len(updates)-2:], []string{"prediction", "done"}) {
		t.Fatalf("unexpected update order: %v", updates)
	}
	if payload.Profile != *rf.Profile || len(payload.Predictions) != len(rf.Predictions) ||
		payload.Predictions[0].ResultHash != rf.Predictions[0].ResultHash {
		t.Fatalf("prediction event %+v, run file %+v", payload, rf.Predictions)
	}
}

func TestRunFailsWhenBehind(t *testing.T) {
	a, _, errOut, home := upPreset04(t)
	code := run([]string{"run", "--max-lag", "1ns", "--duration-ms", "3000"}, a)
	if code != 3 || !strings.Contains(errOut.String(), "fell behind") {
		t.Fatalf("exit %d, stderr:\n%s", code, errOut)
	}
	if entries, _ := os.ReadDir(filepath.Join(home, "runs")); len(entries) != 0 {
		t.Errorf("a failed run left %d run directories", len(entries))
	}
}

func TestConcurrentRunIsRejected(t *testing.T) {
	a, _, errOut, _ := upPreset04(t)
	home, err := stack.Home()
	if err != nil {
		t.Fatal(err)
	}
	st, err := stack.LoadState(home, "flashsale")
	if err != nil {
		t.Fatal(err)
	}
	cs, err := a.docker.ComposePs(t.Context(), st.Project)
	if err != nil {
		t.Fatal(err)
	}
	other, err := pgx.Connect(t.Context(), flashsale.SuperDSN(stack.Endpoints(cs)["pg"][postgresPort], st.Secrets.PGSuper))
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = other.Close(context.WithoutCancel(t.Context())) }()
	if _, err := other.Exec(t.Context(), "SELECT pg_advisory_lock(727274)"); err != nil {
		t.Fatal(err)
	}
	if code := run([]string{"run", "--duration-ms", "1000"}, a); code != 1 || !strings.Contains(errOut.String(), realrun.ErrBusy.Error()) {
		t.Fatalf("exit %d, stderr:\n%s", code, errOut)
	}
}

func TestCancelledRunReleasesLock(t *testing.T) {
	a, _, _, home := upPreset04(t)
	deps, st, closeDB, err := a.stackDeps(t.Context(), "flashsale")
	if err != nil {
		t.Fatal(err)
	}
	defer closeDB()
	simFS, _ := assets.Sim("flashsale")
	scenario, err := flashsale.ResolveScenario(simFS, "")
	if err != nil {
		t.Fatal(err)
	}
	req, err := realrun.BuildRequest(st.Design, scenario, "000000000000002a", 3000)
	if err != nil {
		t.Fatal(err)
	}
	pub := func([]json.RawMessage) {}

	ctx, cancel := context.WithTimeout(t.Context(), 500*time.Millisecond)
	defer cancel()
	rf, _, err := realrun.Execute(ctx, deps, realrun.Options{Request: req, Gen: loadgen.Config{MaxLag: 500 * time.Millisecond}}, pub)
	if !errors.Is(err, context.DeadlineExceeded) && !errors.Is(err, context.Canceled) {
		t.Fatalf("first run: %v", err)
	}
	if rf.Mode != "" {
		t.Error("a cancelled run returned a run file")
	}
	if entries, _ := os.ReadDir(filepath.Join(home, "runs")); len(entries) != 0 {
		t.Errorf("a cancelled run saved %d runs", len(entries))
	}
	if _, _, err := realrun.Execute(t.Context(), deps, realrun.Options{Request: req, Gen: loadgen.Config{MaxLag: 500 * time.Millisecond}}, pub); err != nil {
		t.Fatalf("the second run after a cancel: %v", err)
	}
}

func nsDur(v uint64) time.Duration { return time.Duration(v) } //nolint:gosec // test values are small

func faultScenario(t *testing.T, timeline string) string {
	t.Helper()
	simFS, err := assets.Sim("flashsale")
	if err != nil {
		t.Fatal(err)
	}
	base, err := flashsale.ResolveScenario(simFS, "")
	if err != nil {
		t.Fatal(err)
	}
	file := filepath.Join(t.TempDir(), "scenario.json")
	raw := patchJSON(t, base, map[string]any{"faults": json.RawMessage(timeline)})
	if err := os.WriteFile(file, raw, 0o600); err != nil {
		t.Fatal(err)
	}
	return file
}

func TestPauseStockStoreDuringRun(t *testing.T) {
	a, out, errOut, home := upPreset04(t)
	scenario := faultScenario(t, `[{"at_ms":500,"target":"stock_store","kind":{"kind":"pause","duration_ms":1000}}]`)
	runJSON(t, a, out, errOut, "--scenario", scenario)
	var rf struct {
		LedgerSummary struct {
			Faults []struct {
				AtNs       uint64 `json:"at_ns"`
				Role, Kind string
				Error      string
			} `json:"faults"`
		} `json:"ledger_summary"`
	}
	if err := json.Unmarshal(out.Bytes(), &rf); err != nil {
		t.Fatalf("stdout is not a run file: %v\n%.500s", err, out)
	}
	fs := rf.LedgerSummary.Faults
	if len(fs) != 2 || fs[0].Kind != "pause" || fs[1].Kind != "unpause" || fs[0].Error != "" || fs[1].Error != "" || fs[0].Role != "stock_store" {
		t.Fatalf("faults = %+v", fs)
	}
	if at := nsDur(fs[0].AtNs); at < 400*time.Millisecond || at > 1500*time.Millisecond {
		t.Errorf("pause at %s, want about 500ms", at)
	}
	if gap := nsDur(fs[1].AtNs - fs[0].AtNs); gap < 900*time.Millisecond || gap > 2*time.Second {
		t.Errorf("paused for %s, want about 1s", gap)
	}

	runs, err := os.ReadDir(filepath.Join(home, "runs"))
	if err != nil || len(runs) != 1 {
		t.Fatalf("runs: %v, %v", runs, err)
	}
	f, err := os.Open(filepath.Join(home, "runs", runs[0].Name(), "ledger.jsonl.gz")) //nolint:gosec // test path
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = f.Close() }()
	zr, err := gzip.NewReader(f)
	if err != nil {
		t.Fatal(err)
	}
	slow := 0
	sc := bufio.NewScanner(zr)
	sc.Buffer(nil, 1<<20)
	for sc.Scan() {
		var e struct {
			Intended uint64 `json:"intended_ns"`
			Done     uint64 `json:"done_ns"`
			Outcome  string `json:"outcome"`
		}
		if err := json.Unmarshal(sc.Bytes(), &e); err != nil {
			t.Fatal(err)
		}
		if e.Done-e.Intended >= uint64(900*time.Millisecond) || e.Outcome == "timeout" || e.Outcome == "error" {
			slow++
		}
	}
	if err := sc.Err(); err != nil {
		t.Fatal(err)
	}
	if slow == 0 {
		t.Error("no request was slowed down or failed by the paused stock store")
	}

	st, err := stack.LoadState(home, "flashsale")
	if err != nil {
		t.Fatal(err)
	}
	cs, err := a.docker.ComposePs(t.Context(), st.Project)
	if err != nil {
		t.Fatal(err)
	}
	for _, c := range cs {
		if c.Service == "pg" && c.State != "running" {
			t.Errorf("pg is %q after the run, want running", c.State)
		}
	}
}

// A SIGKILL or restart of the store drops the CLI's direct connection (and its advisory lock); the run must
// reopen it for the final database snapshot and still produce a valid summary.
func TestKillAndRestartStockStoreDuringRun(t *testing.T) {
	cases := []struct {
		name, fault string
		kinds       []string
	}{
		{"kill_with_duration", `{"at_ms":500,"target":"stock_store","kind":{"kind":"kill","duration_ms":1000}}`, []string{"kill", "start"}},
		{"restart", `{"at_ms":500,"target":"stock_store","kind":{"kind":"restart"}}`, []string{"restart"}},
		{"restart_with_duration", `{"at_ms":500,"target":"stock_store","kind":{"kind":"restart","duration_ms":1000}}`, []string{"restart", "start"}},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			a, out, errOut, home := upPreset04(t)
			scenario := faultScenario(t, "["+tc.fault+"]")
			rf := runJSON(t, a, out, errOut, "--scenario", scenario)
			var raw struct {
				LedgerSummary struct {
					Faults []struct{ Kind, Error string } `json:"faults"`
				} `json:"ledger_summary"`
			}
			if err := json.Unmarshal(out.Bytes(), &raw); err != nil {
				t.Fatal(err)
			}
			fs := raw.LedgerSummary.Faults
			if len(fs) != len(tc.kinds) {
				t.Fatalf("faults = %+v, want kinds %v", fs, tc.kinds)
			}
			for i, f := range fs {
				if f.Kind != tc.kinds[i] || f.Error != "" {
					t.Errorf("fault %d = %+v, want kind %s without error", i, f, tc.kinds[i])
				}
			}
			if len(rf.Summary.SimSummary.Checks) == 0 {
				t.Error("the run has no checks: the summary is empty")
			}
			st, err := stack.LoadState(home, "flashsale")
			if err != nil {
				t.Fatal(err)
			}
			cs, err := a.docker.ComposePs(t.Context(), st.Project)
			if err != nil {
				t.Fatal(err)
			}
			for _, c := range cs {
				if c.Service == "pg" && c.State != "running" {
					t.Errorf("pg is %q after the run, want running", c.State)
				}
			}
			// A second run on the same stack still works.
			runJSON(t, a, out, errOut)
		})
	}
}

// patchJSON sets top-level-or-nested object fields of a JSON document: set maps a path of keys and array
// indexes ("boxes", 2, "replicas") to a value.
func TestRefusedFaultTouchesNothing(t *testing.T) {
	a, out, errOut, home := upPreset04(t)
	runJSON(t, a, out, errOut)

	deps, _, closeDB, err := a.deps(t.Context(), "flashsale")
	if err != nil {
		t.Fatal(err)
	}
	defer closeDB()
	orderCount := func() (n int64) {
		t.Helper()
		if err := deps.DB.QueryRow(t.Context(), "SELECT count(*) FROM orders").Scan(&n); err != nil {
			t.Fatal(err)
		}
		return n
	}
	before := orderCount()
	if before == 0 {
		t.Fatal("previous run left no orders to preserve")
	}

	runsDir := filepath.Join(home, "runs")
	runs, err := os.ReadDir(runsDir)
	if err != nil || len(runs) != 1 {
		t.Fatalf("previous run: %v, %v", runs, err)
	}
	scenario := faultScenario(t, `[{"at_ms":100,"target":"stock_store","kind":{"kind":"failover"}}]`)
	out.Reset()
	errOut.Reset()
	if code := run([]string{"run", "--scenario", scenario}, a); code != 1 ||
		!strings.Contains(errOut.String(), "fault 0: failover needs a cache_kv with async replication on role stock_store") {
		t.Fatalf("refused run: exit %d, stderr %s", code, errOut)
	}
	if after := orderCount(); after != before {
		t.Errorf("orders changed from %d to %d", before, after)
	}
	after, err := os.ReadDir(runsDir)
	if err != nil || len(after) != 1 || after[0].Name() != runs[0].Name() {
		t.Errorf("refused run changed saved runs: %v, %v", after, err)
	}
}

func patchJSON(t *testing.T, doc []byte, set map[string]any, at ...any) []byte {
	t.Helper()
	var root any
	if err := json.Unmarshal(doc, &root); err != nil {
		t.Fatal(err)
	}
	node := root
	for _, k := range at {
		switch k := k.(type) {
		case string:
			node = node.(map[string]any)[k]
		case int:
			node = node.([]any)[k]
		}
	}
	for k, v := range set {
		node.(map[string]any)[k] = v
	}
	b, err := json.Marshal(root)
	if err != nil {
		t.Fatal(err)
	}
	return b
}

// backlogFixture is preset 2 at C1 (one replica of 4 threads, SELECT FOR UPDATE) with a fast payment
// provider, and a scenario that arrives faster than it sells and gives up after 500 ms: when the generator
// ends, checkout still holds a backlog of abandoned requests that keep inserting orders and capturing.
func backlogFixture(t *testing.T) (designPath string, scenario func(buyers int) json.RawMessage) {
	t.Helper()
	simFS, err := assets.Sim("flashsale")
	if err != nil {
		t.Fatal(err)
	}
	_, design, err := flashsale.ResolveDesign(simFS, "2")
	if err != nil {
		t.Fatal(err)
	}
	design = patchJSON(t, design, map[string]any{
		"replicas": 1, "threads_per_replica": 4, "pool_size": 4, "per_user_limit_check": "none",
		"app_time": map[string]any{"kind": "constant", "ns": 2_000_000},
	}, "boxes", 2)
	design = patchJSON(t, design, map[string]any{"latency": map[string]any{"kind": "constant", "ns": 1_000_000}, "fail_prob": 0}, "boxes", 4)
	designPath = filepath.Join(t.TempDir(), "design.json")
	if err := os.WriteFile(designPath, design, 0o600); err != nil {
		t.Fatal(err)
	}
	base, err := flashsale.ResolveScenario(simFS, "")
	if err != nil {
		t.Fatal(err)
	}
	base = patchJSON(t, base, map[string]any{"stock": 100000, "per_user_limit": nil}, "skus", 0)
	base = patchJSON(t, base, map[string]any{"max_attempts": 1}, "buyers", "retry")
	return designPath, func(buyers int) json.RawMessage {
		return patchJSON(t, base, map[string]any{
			"count": buyers, "arrival": map[string]any{"kind": "uniform", "window_ms": 2000}, "double_click_prob": 0, "timeout_ms": 500,
		}, "buyers")
	}
}

func checkStatus(t *testing.T, rf engine.RunFile, id string) string {
	t.Helper()
	var sum struct {
		Checks []struct{ ID, Status string } `json:"checks"`
	}
	if err := json.Unmarshal(rf.Summary.SimSummary, &sum); err != nil {
		t.Fatal(err)
	}
	for _, c := range sum.Checks {
		if c.ID == id {
			return c.Status
		}
	}
	t.Fatalf("no check %s", id)
	return ""
}

// sqlLog records every statement a connection sends.
type sqlLog struct {
	mu  sync.Mutex
	sql []string
}

func (l *sqlLog) TraceQueryStart(ctx context.Context, _ *pgx.Conn, d pgx.TraceQueryStartData) context.Context {
	l.mu.Lock()
	l.sql = append(l.sql, strings.ToLower(strings.TrimSpace(d.SQL)))
	l.mu.Unlock()
	return ctx
}

func (l *sqlLog) TraceQueryEnd(context.Context, *pgx.Conn, pgx.TraceQueryEndData) {}

// Abandoned checkout work must never leak from one run into the judging of that run or into the next one
// (review: P6a final, Important 1).
func TestBacklogDrainsBetweenRuns(t *testing.T) {
	designPath, scenario := backlogFixture(t)
	a, _, _, home := upDesign(t, designPath)
	deps, st, closeDB, err := a.stackDeps(t.Context(), "flashsale")
	if err != nil {
		t.Fatal(err)
	}
	defer closeDB()
	cs, err := a.docker.In(stack.Dir(home, "flashsale")).ComposePs(t.Context(), st.Project)
	if err != nil {
		t.Fatal(err)
	}
	dsn := flashsale.SuperDSN(stack.Endpoints(cs)["pg"][postgresPort], st.Secrets.PGSuper)
	other, err := pgx.Connect(t.Context(), dsn)
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = other.Close(context.WithoutCancel(t.Context())) }()
	orders := func() (n int64) {
		if err := other.QueryRow(t.Context(), "SELECT count(*) FROM orders").Scan(&n); err != nil {
			t.Fatal(err)
		}
		return n
	}
	exec := func(ctx context.Context, buyers int, seed string) (engine.RunFile, []engine.LedgerEntry, error) {
		req, err := realrun.BuildRequest(st.Design, scenario(buyers), seed, 2000)
		if err != nil {
			t.Fatal(err)
		}
		start := time.Now()
		rf, ledger, err := realrun.Execute(ctx, deps, realrun.Options{Request: req, Gen: loadgen.Config{MaxLag: 500 * time.Millisecond}}, func([]json.RawMessage) {})
		t.Logf("run of %d buyers: %s, err %v", buyers, time.Since(start).Round(time.Millisecond), err)
		return rf, ledger, err
	}

	// Run 1 ends with a backlog. It is judged only once the backlog is worked off: no order arrives after it
	// returns, and no capture is left without its order.
	rf, ledger, err := exec(t.Context(), 2000, "0000000000000001")
	if err != nil {
		t.Fatal(err)
	}
	timeouts := 0
	for _, e := range ledger {
		if e.Outcome == "timeout" {
			timeouts++
		}
	}
	if timeouts == 0 {
		t.Fatal("run 1 had no timed-out request: the fixture built no backlog")
	}
	n := orders()
	time.Sleep(time.Second)
	if later := orders(); later != n {
		t.Errorf("orders went from %d to %d after run 1 returned: its backlog was still running", n, later)
	}
	if s := checkStatus(t, rf, "payment_order_match"); s == "fail" {
		t.Errorf("run 1: payment_order_match = %s (an orphan capture)", s)
	}

	// Run 2 is cancelled mid-load, leaving checkout busy; run 3 starts at once with fewer buyers. Every order
	// and capture it judges must be its own.
	ctx, cancel := context.WithTimeout(t.Context(), 2*time.Second)
	defer cancel()
	if _, _, err := exec(ctx, 2000, "0000000000000002"); !errors.Is(err, context.DeadlineExceeded) && !errors.Is(err, context.Canceled) {
		t.Fatalf("run 2: %v, want cancelled", err)
	}
	rf, ledger, err = exec(t.Context(), 300, "0000000000000003")
	if err != nil {
		t.Fatalf("run 3 right after a cancelled run: %v", err)
	}
	buyers := map[uint32]bool{}
	for _, e := range ledger {
		buyers[e.Buyer] = true
	}
	rows, err := other.Query(t.Context(), "SELECT DISTINCT buyer FROM orders")
	if err != nil {
		t.Fatal(err)
	}
	ids, err := pgx.CollectRows(rows, pgx.RowTo[int64])
	if err != nil {
		t.Fatal(err)
	}
	for _, b := range ids {
		if !buyers[uint32(b)] { //nolint:gosec // buyer ids are u32
			t.Errorf("run 3's database holds an order of buyer %d, who is not in run 3: left over from run 2", b)
		}
	}
	if s := checkStatus(t, rf, "payment_order_match"); s == "fail" {
		t.Errorf("run 3: payment_order_match = %s (a capture from run 2)", s)
	}

	// The final snapshot reads skus and orders in one read-only REPEATABLE READ transaction.
	log := &sqlLog{}
	cfg, err := pgx.ParseConfig(dsn)
	if err != nil {
		t.Fatal(err)
	}
	cfg.Tracer = log
	traced, err := pgx.ConnectConfig(t.Context(), cfg)
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = traced.Close(context.WithoutCancel(t.Context())) }()
	if _, err := flashsale.Snapshot(t.Context(), traced, time.Now(), 0); err != nil {
		t.Fatal(err)
	}
	if len(log.sql) < 4 || log.sql[0] != "begin isolation level repeatable read read only" || !slices.Contains(log.sql[len(log.sql)-1:], "commit") {
		t.Errorf("snapshot statements: %q", log.sql)
	}
}

func TestAsyncPaymentRun(t *testing.T) {
	// Exercise payment state transitions below checkout saturation. Fakepay sends each
	// webhook copy once, so the default 2,000-buyer spike also tests delivery timeouts.
	simFS, err := assets.Sim("flashsale")
	if err != nil {
		t.Fatal(err)
	}
	scenario, err := flashsale.ResolveScenario(simFS, "")
	if err != nil {
		t.Fatal(err)
	}
	scenario = patchJSON(t, scenario, map[string]any{
		"count": 60, "arrival": map[string]any{"kind": "uniform", "window_ms": 2000},
		"double_click_prob": 0, "retry": map[string]any{"max_attempts": 1, "backoff": map[string]any{"kind": "none"}},
	}, "buyers")
	scenarioPath := filepath.Join(t.TempDir(), "scenario.json")
	if err := os.WriteFile(scenarioPath, scenario, 0o600); err != nil {
		t.Fatal(err)
	}

	constant := func(ns uint64) map[string]any { return map[string]any{"kind": "constant", "ns": ns} }
	webhooks := func(duplicate, late float64) map[string]any {
		return map[string]any{"kind": "on", "delay": constant(0), "duplicate_prob": duplicate,
			"late_auth_prob": late, "late_auth_delay": constant(100_000_000)}
	}
	cases := []struct {
		name       string
		payment    map[string]any
		wantStatus string
		pending    bool
	}{
		{"settles pending", map[string]any{
			"fail_prob": 0, "webhooks": webhooks(1, 0),
			"pending": map[string]any{"kind": "on", "prob": 1, "settle": constant(200_000_000),
				"settle_fail_prob": 0, "status_check": map[string]any{"first_after_ms": 300, "interval_ms": 200, "max_checks": 3}},
		}, "captured", true},
		{"delayed capture", map[string]any{"fail_prob": 0,
			"capture": map[string]any{"kind": "delayed", "after_ms": 100, "auto_void_ms": 600000},
		}, "captured", false},
		{"refunds late authorisation", map[string]any{"fail_prob": 0.5, "webhooks": webhooks(0, 1)}, "refunded", false},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			a, out, errOut, _ := upDesign(t, paymentDesign(t, "4", tc.payment))
			runJSON(t, a, out, errOut, "--scenario", scenarioPath)
			var rf engine.RunFile
			if err := json.Unmarshal(out.Bytes(), &rf); err != nil {
				t.Fatal(err)
			}
			if rf.LedgerSummary == nil || rf.LedgerSummary.UnsettledPayments != 0 {
				t.Fatalf("settled ledger: %+v", rf.LedgerSummary)
			}
			if pending := rf.LedgerSummary.Outcomes[engine.OutcomePending] > 0; pending != tc.pending {
				t.Fatalf("outcomes = %v, want pending=%v", rf.LedgerSummary.Outcomes, tc.pending)
			}
			for _, check := range []string{"oversold", "duplicate_orders", "payment_order_match"} {
				if s := checkStatus(t, rf, check); s != "pass" {
					t.Errorf("%s = %s", check, s)
				}
			}
			deps, _, closeDB, err := a.stackDeps(t.Context(), "flashsale")
			if err != nil {
				t.Fatal(err)
			}
			defer closeDB()
			db, err := flashsale.Snapshot(t.Context(), deps.DB, time.Now(), 0)
			if err != nil {
				t.Fatal(err)
			}
			for _, order := range db.Orders {
				if order.Status == "pending" {
					t.Errorf("order %d remains pending", order.ID)
				}
			}
			req, err := http.NewRequestWithContext(t.Context(), http.MethodGet, deps.Endpoints.Fakepay+"/admin/snapshot", nil)
			if err != nil {
				t.Fatal(err)
			}
			resp, err := deps.HTTP.Do(req)
			if err != nil {
				t.Fatal(err)
			}
			defer func() { _ = resp.Body.Close() }()
			type webhook struct {
				Copies    int  `json:"copies"`
				Delivered bool `json:"delivered"`
			}
			var snap struct {
				Payments []engine.PaymentRecord `json:"payments"`
				Webhooks []webhook              `json:"webhooks"`
			}
			if err := json.NewDecoder(resp.Body).Decode(&snap); err != nil {
				t.Fatal(err)
			}
			payments := make(map[uint64]string)
			var matching int
			for _, payment := range snap.Payments {
				payments[payment.Order] = payment.Status
				if payment.Status == tc.wantStatus {
					matching++
				}
			}
			if matching == 0 {
				t.Errorf("no payment status %q in snapshot", tc.wantStatus)
			}
			for _, order := range db.Orders {
				if order.Status == "confirmed" && payments[order.ID] != "captured" {
					t.Errorf("confirmed order %d has payment status %q", order.ID, payments[order.ID])
				}
			}
			if t.Failed() {
				var undelivered, unrefunded int
				for _, hook := range snap.Webhooks {
					if !hook.Delivered {
						undelivered++
					}
				}
				for _, order := range db.Orders {
					if order.Status == "cancelled" && payments[order.ID] == "captured" {
						unrefunded++
					}
				}
				t.Logf("%d/%d webhook events undelivered; %d cancelled orders still captured", undelivered, len(snap.Webhooks), unrefunded)
			}
			if tc.pending && !slices.ContainsFunc(snap.Webhooks, func(h webhook) bool { return h.Copies == 2 }) {
				t.Error("no duplicate settlement webhook recorded")
			}
		})
	}
}
