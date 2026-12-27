//go:build integration

package main

import (
	"bytes"
	"context"
	"crypto/rand"
	"encoding/json"
	"fmt"
	"net/http"
	"net/url"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/valkey-io/valkey-go"

	"github.com/chinmay29hub/failcraft/cli/internal/assets"
	"github.com/chinmay29hub/failcraft/cli/internal/docker"
	"github.com/chinmay29hub/failcraft/cli/internal/engine"
	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
	"github.com/chinmay29hub/failcraft/cli/internal/loadgen"
	realrun "github.com/chinmay29hub/failcraft/cli/internal/run"
	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

const asyncTestSKU = "sku-0"
const asyncStaleMarker = "stock-restored:task16-leftover"

type asyncTestStack struct {
	home  string
	deps  realrun.Deps
	state stack.State
}

func TestPreset08ResetsAndSettlesAsyncWork(t *testing.T) {
	s := upAsyncTestStack(t, asyncTestDesign(t, "8", 700_000_000))
	if s.deps.Async == nil || s.deps.Async.Valkey == nil || s.deps.Async.Rabbit == nil || len(s.deps.Endpoints.Jobs) != 6 {
		t.Fatal("preset 08 did not expose its stock, broker and six job endpoints")
	}
	if len(s.deps.Async.Valkey.Replicas) != 1 || !s.deps.Async.DeadLetter {
		t.Fatal("preset 08 must expose a Valkey replica and dead-letter queue")
	}

	first := s.run(t, 10, 6, "000000000000002a")
	if first.Summary.EndTimeNs < uint64(700*time.Millisecond) {
		t.Fatal("the run finished before the worker could finish a purchase")
	}
	s.assertKVRun(t, first, 10, 6)

	// Keep the jobs idle while planting leftovers so the next production run must clear them.
	for _, job := range s.deps.Endpoints.Jobs {
		s.request(t, http.MethodPost, job.URL+"/admin/reset", []byte(`{"seed":43,"payment_window_ms":60000}`), nil, nil)
	}
	if _, err := s.deps.DB.Exec(t.Context(), `
WITH stale AS (
    INSERT INTO orders (req, attempt, buyer, sku, qty, key, status)
    VALUES (900000, 1, 900000, 'sku-0', 1, 'stale-task16', 'pending') RETURNING id
)
INSERT INTO outbox(order_id, payload)
SELECT id, jsonb_build_object('type', 'order_created', 'order', id, 'key', 'stale-task16', 'buyer', 900000,
    'sku', 'sku-0', 'qty', 1, 'req', 900000, 'attempt', 1) FROM stale;
INSERT INTO idempotency_keys (key, status) VALUES ('stale-task16', 'in_flight');`); err != nil {
		t.Fatalf("seed disposable SQL leftovers: %v", err)
	}
	s.queueFixture(t, s.deps.Async.Queue)
	s.queueFixture(t, s.deps.Async.Queue+".dlq")
	s.waitForQueues(t, 1)
	primary := s.valkey(t, s.deps.Async.Valkey.PrimaryAddress)
	for key, value := range map[string]string{"stock:" + asyncTestSKU: "1", asyncStaleMarker: "1"} {
		if err := primary.Do(t.Context(), primary.B().Set().Key(key).Value(value).Build()).Error(); err != nil {
			t.Fatalf("seed disposable Valkey leftovers: %v", err)
		}
	}

	second := s.run(t, 8, 3, "000000000000002b")
	s.assertKVRun(t, second, 8, 3)
	var leftovers int64
	if err := s.deps.DB.QueryRow(t.Context(), `SELECT (SELECT count(*) FROM orders WHERE buyer = 900000)
		+ (SELECT count(*) FROM idempotency_keys WHERE key = 'stale-task16')
		+ (SELECT count(*) FROM outbox WHERE payload->>'key' = 'stale-task16')`).Scan(&leftovers); err != nil || leftovers != 0 {
		t.Fatalf("stale SQL rows after second run = %d (%v)", leftovers, err)
	}
	if err := primary.Do(t.Context(), primary.B().Get().Key(asyncStaleMarker).Build()).Error(); !valkey.IsValkeyNil(err) {
		t.Fatalf("expired stock compensation marker was not cleared during reset (%v)", err)
	}
}

func TestPreset06RunsWithManagedUnits(t *testing.T) {
	s := upAsyncTestStack(t, asyncTestDesign(t, "6", 0))
	if s.deps.Async == nil || s.deps.Async.Layout != flashsale.LayoutUnits || len(s.deps.Endpoints.Jobs) != 1 {
		t.Fatal("preset 06 did not expose the units layout and expiry job")
	}
	rf := s.run(t, 6, 3, "000000000000002a")
	s.assertStockSummary(t, rf, 6, 3, false)
	s.assertSettledOrders(t, 3)
	var sold, free int64
	if err := s.deps.DB.QueryRow(t.Context(), `SELECT count(*) FILTER (WHERE status='sold'),
		count(*) FILTER (WHERE status='free') FROM units WHERE sku=$1`, asyncTestSKU).Scan(&sold, &free); err != nil || sold != 3 || free != 3 {
		t.Fatalf("units after run: %d sold, %d free (%v)", sold, free, err)
	}
}

func upAsyncTestStack(t *testing.T, design string) asyncTestStack {
	t.Helper()
	if _, err := docker.SystemExec(t.Context(), nil, "info", "--format", "{{.ServerVersion}}"); err != nil {
		t.Skip("Docker is unavailable for the isolated Compose integration test")
	}
	home := t.TempDir()
	project := "failcraft-it-async-" + strings.ToLower(rand.Text()[:12])
	t.Setenv("FAILCRAFT_HOME", home)
	t.Setenv("FAILCRAFT_PROJECT", project)
	a, _, stderr := realApp()
	t.Cleanup(func() {
		if _, err := os.Stat(stack.ComposePath(home, flashsale.SimID)); err != nil {
			return
		}
		ctx, cancel := context.WithTimeout(context.Background(), 45*time.Second)
		defer cancel()
		if err := a.docker.In(stack.Dir(home, flashsale.SimID)).ComposeDown(ctx, project, true); err != nil {
			t.Errorf("failed to clean up isolated project %s: %s", project, scrubAsyncTestError(home, err.Error()))
		}
	})
	if code := run([]string{"up", flashsale.SimID, "--target", "docker", "--design", design, "--yes", "--no-ui"}, a); code != 0 {
		compose := stack.ComposePath(home, flashsale.SimID)
		if _, err := os.Stat(compose); err == nil {
			ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
			logs, err := docker.SystemExec(ctx, nil, "compose", "--project-directory", filepath.Dir(compose), "-p", project,
				"-f", compose, "logs", "--no-color", "--tail", "8")
			cancel()
			if err == nil && len(logs) > 0 {
				t.Log(scrubAsyncTestError(home, string(logs)))
			}
		}
		t.Fatalf("up isolated project %s: exit %d\n%s", project, code, scrubAsyncTestError(home, stderr.String()))
	}
	deps, st, closeDeps, err := a.stackDeps(t.Context(), flashsale.SimID)
	if err != nil {
		t.Fatalf("open isolated stack endpoints: %s", scrubAsyncTestError(home, err.Error()))
	}
	t.Cleanup(closeDeps)
	if st.Project != project {
		t.Fatal("stack dependencies were resolved for a project other than the isolated fixture")
	}
	return asyncTestStack{home: home, deps: deps, state: st}
}

func asyncTestDesign(t *testing.T, preset string, workerDelay int64) string {
	t.Helper()
	simFS, err := assets.Sim(flashsale.SimID)
	if err != nil {
		t.Fatal(err)
	}
	_, raw, err := flashsale.ResolveDesign(simFS, preset)
	if err != nil {
		t.Fatal(err)
	}
	var design struct {
		Boxes []struct{ Kind string } `json:"boxes"`
	}
	if err := json.Unmarshal(raw, &design); err != nil {
		t.Fatal(err)
	}
	for i, box := range design.Boxes {
		if box.Kind == "payment" {
			raw = patchJSON(t, raw, map[string]any{"fail_prob": 0, "latency": map[string]any{"kind": "constant", "ns": 1_000_000}}, "boxes", i)
		}
		if box.Kind == "worker" && workerDelay > 0 {
			raw = patchJSON(t, raw, map[string]any{"process_time": map[string]any{"kind": "constant", "ns": workerDelay}}, "boxes", i)
		}
	}
	path := filepath.Join(t.TempDir(), "design.json")
	if err := os.WriteFile(path, raw, 0o600); err != nil {
		t.Fatal(err)
	}
	return path
}

func (s asyncTestStack) run(t *testing.T, stock, buyers int, seed string) engine.RunFile {
	t.Helper()
	scenario := json.RawMessage(fmt.Sprintf(`{
        "skus":[{"id":"sku-0","stock":%d,"per_user_limit":1}],
        "buyers":{"count":%d,"arrival":{"kind":"uniform","window_ms":100},"double_click_prob":0,
          "double_click_delay":{"kind":"constant","ns":0},"think_time":{"kind":"constant","ns":0},
          "retry":{"max_attempts":1,"backoff":{"kind":"none"}},"timeout_ms":5000},
        "payment_window_ms":60000}`, stock, buyers))
	req, err := realrun.BuildRequest(s.state.Design, scenario, seed, 400)
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(t.Context(), 90*time.Second)
	defer cancel()
	rf, ledger, err := realrun.Execute(ctx, s.deps, realrun.Options{Request: req, Gen: loadgen.Config{MaxLag: 500 * time.Millisecond}}, func([]json.RawMessage) {})
	if err != nil {
		t.Fatalf("execute isolated run: %s", scrubAsyncTestError(s.home, err.Error()))
	}
	if rf.Mode != "real" || len(ledger) != buyers {
		t.Fatalf("run mode %q, %d ledger entries, want real and %d", rf.Mode, len(ledger), buyers)
	}
	return rf
}

func (s asyncTestStack) assertStockSummary(t *testing.T, rf engine.RunFile, initial, buyers int, cached bool) {
	t.Helper()
	var summary struct {
		SKUs []struct {
			ID        string `json:"id"`
			Confirmed int    `json:"confirmed"`
			Initial   int    `json:"initial"`
			Row       int    `json:"row_value"`
			Cache     *int   `json:"cache_value"`
		} `json:"skus"`
	}
	if err := json.Unmarshal(rf.Summary.SimSummary, &summary); err != nil || len(summary.SKUs) != 1 {
		t.Fatalf("decode one SKU in run summary: %v", err)
	}
	sku := summary.SKUs[0]
	if sku.ID != asyncTestSKU || sku.Confirmed != buyers || sku.Initial != initial {
		t.Fatalf("summary SKU %q, initial %d, confirmed %d, want %s, %d, %d", sku.ID, sku.Initial, sku.Confirmed, asyncTestSKU, initial, buyers)
	}
	remaining := initial - buyers
	if cached {
		if sku.Cache == nil {
			t.Fatal("summary did not report cache_value for the Valkey layout")
		}
		if sku.Row != initial || *sku.Cache != remaining {
			t.Fatalf("summary SQL row %d and cache %d, want SQL row %d and cache %d", sku.Row, *sku.Cache, initial, remaining)
		}
	} else if sku.Row != remaining || sku.Cache != nil {
		t.Fatalf("summary SQL row %d, want remaining %d without a cache", sku.Row, remaining)
	}
}

func (s asyncTestStack) assertSettledOrders(t *testing.T, buyers int) {
	t.Helper()
	var orders, confirmed, first, last int
	if err := s.deps.DB.QueryRow(t.Context(), `SELECT count(*), count(*) FILTER (WHERE status='confirmed'),
		coalesce(min(id), 0), coalesce(max(id), 0) FROM orders`).Scan(&orders, &confirmed, &first, &last); err != nil ||
		orders != buyers || confirmed != buyers || first != 1 || last != buyers {
		t.Fatalf("settled orders=%d confirmed=%d IDs=%d..%d (%v), want %d confirmed and IDs starting at 1", orders, confirmed, first, last, err, buyers)
	}
	for _, job := range s.deps.Endpoints.Jobs {
		var state struct{ Pending int }
		s.request(t, http.MethodGet, job.URL+"/admin/state", nil, nil, &state)
		if state.Pending != 0 {
			t.Fatalf("job %s still has %d pending after settlement", job.Name, state.Pending)
		}
	}
}

func (s asyncTestStack) assertKVRun(t *testing.T, rf engine.RunFile, initial, buyers int) {
	t.Helper()
	s.assertStockSummary(t, rf, initial, buyers, true)
	s.assertSettledOrders(t, buyers)
	var outbox, unsent int
	if err := s.deps.DB.QueryRow(t.Context(), `SELECT count(*), count(*) FILTER (WHERE sent_at IS NULL) FROM outbox`).Scan(&outbox, &unsent); err != nil || outbox != buyers || unsent != 0 {
		t.Fatalf("outbox rows=%d unsent=%d (%v), want %d sent rows", outbox, unsent, err, buyers)
	}
	if len(rf.Buckets) == 0 {
		t.Fatal("run did not report metric buckets")
	}
	finalGauges := rf.Buckets[len(rf.Buckets)-1].Gauges
	for _, id := range []string{`stock_remaining{sku="sku-0"}`, `stock_drift{sku="sku-0"}`, `outbox_pending{box="relay"}`,
		`queue_depth{box="orders"}`, `inflight{box="orders"}`} {
		if _, ok := finalGauges[id]; !ok {
			t.Errorf("final bucket is missing gauge %s", id)
		}
	}
	if got := finalGauges[`stock_remaining{sku="sku-0"}`]; got != float64(initial-buyers) {
		t.Errorf("stock_remaining gauge = %v, want %d from Valkey", got, initial-buyers)
	}
	if got := finalGauges[`stock_drift{sku="sku-0"}`]; got != 0 {
		t.Errorf("settled stock_drift gauge = %v, want zero", got)
	}
	s.waitForQueues(t, 0)
	remaining := int64(initial - buyers)
	for _, addr := range []string{s.deps.Async.Valkey.PrimaryAddress, s.deps.Async.Valkey.Replicas[0].Address} {
		client := s.valkey(t, addr)
		awaitAsyncCondition(t, "Valkey primary or replica stock", func(ctx context.Context) (bool, error) {
			value, err := client.Do(ctx, client.B().Get().Key("stock:"+asyncTestSKU).Build()).AsInt64()
			return value == remaining, err
		})
	}
}

func (s asyncTestStack) valkey(t *testing.T, address string) valkey.Client {
	t.Helper()
	c, err := valkey.NewClient(valkey.ClientOption{InitAddress: []string{address}, Password: s.deps.Async.Valkey.Password,
		ForceSingleClient: true, DisableCache: true})
	if err != nil {
		t.Fatalf("connect disposable Valkey: %s", scrubAsyncTestError(s.home, err.Error()))
	}
	t.Cleanup(c.Close)
	return c
}

func (s asyncTestStack) queueFixture(t *testing.T, name string) {
	t.Helper()
	admin := s.deps.Async.Rabbit
	payload, err := json.Marshal(map[string]any{"properties": map[string]any{}, "routing_key": name,
		"payload":          `{"type":"order_requested","buyer":900000,"sku":"sku-0","qty":1,"req":900000,"attempt":1,"key":"stale-task16"}`,
		"payload_encoding": "string"})
	if err != nil {
		t.Fatal(err)
	}
	var result struct{ Routed bool }
	s.request(t, http.MethodPost, admin.BaseURL+"/api/exchanges/%2F/amq.default/publish", payload, admin, &result)
	if !result.Routed {
		t.Fatalf("fixture message did not reach %s", name)
	}
}

func (s asyncTestStack) waitForQueues(t *testing.T, want int) {
	t.Helper()
	for _, name := range []string{s.deps.Async.Queue, s.deps.Async.Queue + ".dlq"} {
		awaitAsyncCondition(t, fmt.Sprintf("%d message(s) in %s", want, name), func(ctx context.Context) (bool, error) {
			ready, unacked, err := s.deps.Async.Rabbit.Queue(ctx, name)
			return ready == want && unacked == 0, err
		})
	}
}

func awaitAsyncCondition(t *testing.T, detail string, check func(context.Context) (bool, error)) {
	t.Helper()
	ctx, cancel := context.WithTimeout(t.Context(), 12*time.Second)
	defer cancel()
	ticker := time.NewTicker(100 * time.Millisecond)
	defer ticker.Stop()
	var lastErr error
	for {
		ok, err := check(ctx)
		if err == nil && ok {
			return
		}
		if ctx.Err() == nil {
			lastErr = err
		}
		select {
		case <-ctx.Done():
			t.Fatalf("timed out waiting for %s (last response error: %v)", detail, lastErr)
		case <-ticker.C:
		}
	}
}

func (s asyncTestStack) request(t *testing.T, method, endpoint string, body []byte, auth *flashsale.RabbitAdmin, dst any) {
	t.Helper()
	ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
	defer cancel()
	req, err := http.NewRequestWithContext(ctx, method, endpoint, bytes.NewReader(body))
	if err != nil {
		t.Fatal(err)
	}
	if body != nil {
		req.Header.Set("Content-Type", "application/json")
	}
	if auth != nil {
		req.SetBasicAuth(auth.User, auth.Password)
	}
	client := &http.Client{CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }}
	resp, err := client.Do(req)
	if err != nil {
		t.Fatalf("%s %s: %s", method, endpoint, scrubAsyncTestError(s.home, err.Error()))
	}
	defer func() { _ = resp.Body.Close() }()
	if resp.StatusCode < 200 || resp.StatusCode >= 300 {
		t.Fatalf("%s %s returned HTTP %d", method, endpoint, resp.StatusCode)
	}
	if dst != nil {
		if err := json.NewDecoder(resp.Body).Decode(dst); err != nil {
			t.Fatalf("decode %s response: %v", endpoint, err)
		}
	}
}

// The fixture owns this Compose file. Its credentials may appear in startup errors from dependencies.
func scrubAsyncTestError(home, message string) string {
	raw, err := os.ReadFile(stack.ComposePath(home, flashsale.SimID))
	if err != nil {
		return message
	}
	var compose struct {
		Services map[string]struct{ Environment map[string]string }
	}
	if err := json.Unmarshal(raw, &compose); err != nil {
		return message
	}
	for _, service := range compose.Services {
		for key, value := range service.Environment {
			secret := ""
			switch {
			case strings.HasSuffix(key, "_PASSWORD"), strings.HasSuffix(key, "_PASS"):
				secret = value
			case key == "FAILCRAFT_DSN", key == "FAILCRAFT_AMQP":
				if u, err := url.Parse(value); err == nil && u.User != nil {
					secret, _ = u.User.Password()
				}
			}
			if secret != "" {
				message = strings.ReplaceAll(message, secret, "[redacted]")
			}
		}
	}
	return message
}
