//go:build integration

package main

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"net/url"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/valkey-io/valkey-go"

	"github.com/chinmay29hub/failcraft/cli/internal/assets"
	"github.com/chinmay29hub/failcraft/cli/internal/engine"
	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
	"github.com/chinmay29hub/failcraft/cli/internal/loadgen"
	realrun "github.com/chinmay29hub/failcraft/cli/internal/run"
	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

func TestValkeyFailoverAndRepeatRun(t *testing.T) {
	s := upAsyncTestStack(t, asyncTestDesign(t, "8", 0))
	if s.deps.Async == nil || s.deps.Async.Valkey == nil || len(s.deps.Async.Valkey.Replicas) != 1 ||
		s.deps.Faults == nil || s.deps.Faults.Toxi == nil {
		t.Fatal("preset 08 did not expose the primary, replica and fault proxy")
	}
	simFS, err := assets.Sim(flashsale.SimID)
	if err != nil {
		t.Fatal(err)
	}
	scenario, err := flashsale.ResolveScenario(simFS, "redis-failover")
	if err != nil {
		t.Fatal(err)
	}
	scenario = patchJSON(t, scenario, map[string]any{"count": 40, "double_click_prob": 0,
		"arrival": map[string]any{"kind": "uniform", "window_ms": 1000}}, "buyers")
	scenario = patchJSON(t, scenario, map[string]any{"stock": 80}, "skus", 0)
	// With a delay longer than the first 500 ms of traffic, writes before the scenario's
	// scheduled failover cannot reach the replica even if the traffic timing varies.
	s.deps.Async.ValkeyLagMS, s.deps.Async.ValkeyJitterMS = 750, 0
	first := executeValkeyFailoverTest(t, s, scenario, "000000000000002a", 1800, nil)
	var lost uint64
	for _, b := range first.Buckets {
		lost += b.Counters[`failover_lost_writes_total{box="kv"}`]
	}
	if lost == 0 {
		t.Fatal("failover did not report any lost Valkey writes")
	}
	if first.LedgerSummary == nil || len(first.LedgerSummary.Faults) != 2 {
		t.Fatal("expected one failover and one restart in the run ledger")
	}
	for i, want := range []string{"failover", "start"} {
		action := first.LedgerSummary.Faults[i]
		if action.Kind != want || action.Role != "stock_store" || action.Error != "" {
			t.Errorf("fault action %d: kind %q, role %q, error %q", i, action.Kind, action.Role, scrubAsyncTestError(s.home, action.Error))
		}
	}
	var route struct{ Upstream string }
	proxy := s.deps.Faults.Toxi.Base + "/proxies/" + url.PathEscape(s.deps.Async.Valkey.StockProxy)
	s.request(t, http.MethodGet, proxy, nil, nil, &route)
	if route.Upstream != s.deps.Async.Valkey.Replicas[0].Upstream {
		t.Fatalf("post-failover stock route points to %q, want promoted replica", route.Upstream)
	}
	assertPromotedValkey(t, s)
	// Each CLI run resolves the published ports afresh. A restarted container can be
	// assigned another random loopback port even though its internal DNS name is stable.
	previousPrimary := s.deps.Async.Valkey.PrimaryAddress
	a, _, _ := realApp()
	deps, st, closeDeps, err := a.stackDeps(t.Context(), flashsale.SimID)
	if err != nil {
		t.Fatalf("open repeat-run stack endpoints: %s", scrubAsyncTestError(s.home, err.Error()))
	}
	t.Cleanup(closeDeps)
	if st.Project != s.state.Project || deps.Async == nil || deps.Async.Valkey == nil || len(deps.Async.Valkey.Replicas) != 1 {
		t.Fatal("repeat run did not resolve the same isolated project and Valkey layout")
	}
	s.deps = deps
	t.Logf("Valkey primary published endpoint after restart: %s (before: %s)", deps.Async.Valkey.PrimaryAddress, previousPrimary)

	// Delay the first purchase on run 2 so a metric tick can observe the production reset
	// without manually resetting the role or the stock route in this fixture.
	clean := patchJSON(t, scenario, map[string]any{"faults": []any{}})
	clean = patchJSON(t, clean, map[string]any{"stock": 9}, "skus", 0)
	clean = patchJSON(t, clean, map[string]any{"count": 3, "arrival": map[string]any{"kind": "uniform", "window_ms": 50},
		"think_time": map[string]any{"kind": "constant", "ns": 1_600_000_000}}, "buyers")
	s.deps.Async.ValkeyLagMS = 1
	preload := make(chan error, 1)
	var probeOnce sync.Once
	second := executeValkeyFailoverTest(t, s, clean, "000000000000002b", 2400, func(updates []json.RawMessage) {
		for _, raw := range updates {
			var event struct {
				Type  string `json:"type"`
				NowNS uint64 `json:"now_ns"`
			}
			if json.Unmarshal(raw, &event) == nil && event.Type == "progress" && event.NowNS > 0 {
				probeOnce.Do(func() { preload <- s.checkCanonicalValkey(t.Context(), proxy, 9) })
				break
			}
		}
	})
	select {
	case err := <-preload:
		if err != nil {
			t.Fatalf("repeat run did not restore Valkey before load: %s", scrubAsyncTestError(s.home, err.Error()))
		}
	default:
		t.Fatal("repeat run did not publish a tick before checking the reset")
	}
	if second.LedgerSummary == nil || len(second.LedgerSummary.Faults) != 0 || checkStatus(t, second, "oversold") != "pass" {
		t.Fatal("repeat run did not complete without faults or oversell")
	}
	s.assertKVRun(t, second, 9, 3)
}

func assertPromotedValkey(t *testing.T, s asyncTestStack) {
	t.Helper()
	replica := s.valkey(t, s.deps.Async.Valkey.Replicas[0].Address)
	ctx, cancel := context.WithTimeout(t.Context(), time.Second)
	defer cancel()
	info, err := replica.Do(ctx, replica.B().Info().Section("replication").Build()).ToString()
	if err != nil {
		t.Fatalf("read promoted Valkey role: %s", scrubAsyncTestError(s.home, err.Error()))
	}
	if !strings.Contains(info, "role:master\r\n") {
		t.Fatal("the promoted Valkey endpoint did not report the primary role")
	}
}

func executeValkeyFailoverTest(t *testing.T, s asyncTestStack, scenario json.RawMessage, seed string, duration uint64, publish realrun.Publisher) engine.RunFile {
	t.Helper()
	req, err := realrun.BuildRequest(s.state.Design, scenario, seed, duration)
	if err != nil {
		t.Fatal(err)
	}
	if publish == nil {
		publish = func([]json.RawMessage) {}
	}
	ctx, cancel := context.WithTimeout(t.Context(), 90*time.Second)
	defer cancel()
	rf, _, err := realrun.Execute(ctx, s.deps, realrun.Options{Request: req, Gen: loadgen.Config{MaxLag: 500 * time.Millisecond}}, publish)
	if err != nil {
		t.Errorf("execute disposable Valkey failover: %s", scrubAsyncTestError(s.home, err.Error()))
		s.logFailoverEndpoints(t)
		t.FailNow()
	}
	return rf
}

func (s asyncTestStack) logFailoverEndpoints(t *testing.T) {
	t.Helper()
	ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
	defer cancel()
	a, _, _ := realApp()
	cs, err := a.docker.In(stack.Dir(s.home, flashsale.SimID)).ComposePs(ctx, s.state.Project)
	if err == nil {
		v := s.deps.Async.Valkey
		eps := stack.Endpoints(cs)
		primary, _, _ := strings.Cut(v.PrimaryUpstream, ":")
		replica, _, _ := strings.Cut(v.Replicas[0].Upstream, ":")
		t.Logf("Valkey endpoints before execution and after failure: primary %s -> %s, replica %s -> %s",
			v.PrimaryAddress, eps[primary][6379], v.Replicas[0].Address, eps[replica][6379])
	}
	var route struct{ Upstream string }
	s.request(t, http.MethodGet, s.deps.Faults.Toxi.Base+"/proxies/"+url.PathEscape(s.deps.Async.Valkey.StockProxy), nil, nil, &route)
	t.Logf("Valkey stock route after failure: %s", route.Upstream)
}

func (s asyncTestStack) checkCanonicalValkey(ctx context.Context, proxy string, stock int64) error {
	ctx, cancel := context.WithTimeout(ctx, 800*time.Millisecond)
	defer cancel()
	v := s.deps.Async.Valkey
	primary, err := v.Values(ctx, []string{asyncTestSKU})
	if err != nil {
		return fmt.Errorf("read primary stock: %w", err)
	}
	if primary[asyncTestSKU] != stock {
		return fmt.Errorf("primary stock was %d, want %d", primary[asyncTestSKU], stock)
	}
	replica, err := valkey.NewClient(valkey.ClientOption{InitAddress: []string{v.Replicas[0].Address},
		Password: v.Password, ForceSingleClient: true, DisableCache: true})
	if err != nil {
		return fmt.Errorf("connect to reset replica: %w", err)
	}
	defer replica.Close()
	value, err := replica.Do(ctx, replica.B().Get().Key("stock:"+asyncTestSKU).Build()).AsInt64()
	if err != nil {
		return fmt.Errorf("read replica stock: %w", err)
	}
	if value != stock {
		return fmt.Errorf("replica stock was %d, want %d", value, stock)
	}
	info, err := replica.Do(ctx, replica.B().Info().Section("replication").Build()).ToString()
	if err != nil {
		return fmt.Errorf("read replica role: %w", err)
	}
	if !strings.Contains(info, "role:slave\r\n") || !strings.Contains(info, "master_link_status:up\r\n") {
		return errors.New("replica was not following the primary")
	}
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, proxy, nil)
	if err != nil {
		return err
	}
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		return err
	}
	defer func() { _ = resp.Body.Close() }()
	if resp.StatusCode != http.StatusOK {
		return fmt.Errorf("read stock route: HTTP %d", resp.StatusCode)
	}
	var route struct{ Upstream string }
	if err := json.NewDecoder(resp.Body).Decode(&route); err != nil {
		return err
	}
	if route.Upstream != v.PrimaryUpstream {
		return fmt.Errorf("reset stock route points to %q, want %q", route.Upstream, v.PrimaryUpstream)
	}
	return nil
}
