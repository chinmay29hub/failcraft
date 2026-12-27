//go:build e2e

package e2e

import (
	"bytes"
	"context"
	"encoding/json"
	"net"
	"net/http"
	"net/url"
	"slices"
	"strconv"
	"sync"
	"testing"
	"time"

	"github.com/jackc/pgx/v5"
	"github.com/valkey-io/valkey-go"

	"github.com/chinmay29hub/failcraft/cli/internal/docker"
	"github.com/chinmay29hub/failcraft/cli/internal/engine"
	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

func TestPreset5BatchesDecrements(t *testing.T) {
	up(t, preset(t, 5))
	scenario := defaultScenario(t)
	baseline, _ := runReal(t, scenario, seed2a)
	assertCheckStatus(t, baseline, "oversold", "pass")
	count, peak := batchStats(baseline)
	t.Logf("default stock: %d confirmed orders, %d stock batches, maximum batch size %d",
		sumCounter(baseline, "orders_confirmed_total"), count, peak)

	// Sold-out requests still enter a batch. Supply stock for every buyer to compare the
	// number of stock batches to the number of individually confirmed orders.
	rf, _ := runReal(t, patch(t, scenario, map[string]any{"/skus/0/stock": 2000}), seed2a)
	assertCheckStatus(t, rf, "oversold", "pass")
	batches, peak := batchStats(rf)
	confirmed := sumCounter(rf, "orders_confirmed_total")
	// Confirmed orders are a lower bound on batched decrements because a payment can fail
	// after a decrement. The run file exports histogram counts and quantiles.
	if batches == 0 || confirmed <= batches {
		t.Fatalf("%d confirmed orders in %d stock batches (max batch size %d), want confirmation of more than one decrement per batch on average",
			confirmed, batches, peak)
	}
	t.Logf("%d confirmed orders / %d stock batches (mean batch size at least %.2f, max %d)",
		confirmed, batches, float64(confirmed)/float64(batches), peak)
}

func batchStats(rf engine.RunFile) (count, peak uint64) {
	for _, bucket := range rf.Buckets {
		h := bucket.Histograms[`batch_size{box="pg"}`]
		count += h.Count
		peak = max(peak, h.MaxNs)
	}
	return count, peak
}

func TestPreset6NoOversellNoHotLock(t *testing.T) {
	scenario := sweepScenario(t)
	waiters := map[int]int{}
	rate := map[int]float64{}
	for _, n := range []int{6, 2} {
		up(t, sweepDesign(t, n, 2, 32))
		stop := lockWaiters(t)
		rf, ledger := runReal(t, scenario, seed2a)
		waiters[n], rate[n] = stop(), goodput(ledger)
		assertCheckStatus(t, rf, "oversold", "pass")
		t.Logf("preset %02d: %d peak lock waiters, %.1f confirmed orders/s", n, waiters[n], rate[n])
	}
	// A sampled gauge: a few stray waiters are noise (preset 06 sampled 2, 7 and 10 across identical runs on a loaded host, preset 02 always 30-31), so preset 06 may reach half of preset 02's queue (floor 2).
	if waiters[6] > max(2, waiters[2]/2) || waiters[2] < 8 {
		t.Errorf("peak lock waiters: preset 06 = %d, preset 02 = %d, want preset 06 <= max(2, half of preset 02) and preset 02 >= 8", waiters[6], waiters[2])
	}
	if rate[2] == 0 || rate[6] < 1.5*rate[2] {
		t.Errorf("goodput: preset 06 = %.1f, preset 02 = %.1f, want preset 06 to reach 1.5 times preset 02", rate[6], rate[2])
	}
}

func TestPreset6ExpiryReleasesHolds(t *testing.T) {
	design := patch(t, preset(t, 6), map[string]any{
		"/boxes/4/latency":    map[string]any{"kind": "constant", "ns": 4_500_000_000},
		"/boxes/4/fail_prob":  0,
		"/boxes/4/timeout_ms": 6000,
	})
	up(t, design)
	// Keep all requests within the 16 checkout slots while they wait for slow payment.
	scenario := patch(t, readTestdata(t, "flashsale/scenarios/reservation-ttl-demo.json"), map[string]any{"/buyers/count": 12})
	rf, _ := runReal(t, scenario, seed2a)
	if count := sumCounter(rf, `expired_total{box="expiry"}`); count == 0 {
		t.Error("no reservation expired with a payment response after the three-second window")
	} else {
		t.Logf("expired %d reservations", count)
	}
	for _, id := range []string{"oversold", "duplicate_orders", "per_user_limit", "payment_order_match"} {
		assertCheckStatus(t, rf, id, "pass")
	}
}

func TestPreset7FalseSoldOut(t *testing.T) {
	// The real-mode estimate needs unsold stock at the end of the run. Matching the
	// buyer count to stock lets uneven demand deplete individual buckets first.
	scenario := patch(t, defaultScenario(t), map[string]any{"/buyers/count": 500})
	up(t, preset(t, 7))
	rf, _ := runReal(t, scenario, seed2a)
	c := check(t, rf, "undersold")
	t.Logf("preset 07 undersold estimate: %s, value %g", c.Status, c.Value)
	if c.Status != "warn" || c.Value <= 0 || !c.Estimate {
		t.Errorf("preset 07 undersold = %s, value %g, estimate %t, want an estimated positive warning", c.Status, c.Value, c.Estimate)
	}
	up(t, preset(t, 4))
	rf, _ = runReal(t, scenario, seed2a)
	assertCheckStatus(t, rf, "undersold", "pass")
}

func TestPreset8FailoverLosesWritesAndReconcilerRepairs(t *testing.T) {
	rf := runPreset8Failover(t, true)
	assertValkeyWritesLost(t, rf)
	const driftID = `stock_drift{sku="sku-0"}`
	changed := slices.IndexFunc(rf.Buckets, func(b engine.BucketSnapshot) bool {
		return b.EndNs >= uint64(500*time.Millisecond) && b.Gauges[driftID] != 0
	})
	if changed < 0 {
		t.Error("no nonzero stock drift was sampled after failover")
	} else {
		t.Logf("sampled stock drift after failover: %g", rf.Buckets[changed].Gauges[driftID])
	}
	if n := sumCounter(rf, `reconciled_total{box="recon",kind="stock"}`); n == 0 {
		t.Error("the reconciler did not repair stock")
	} else {
		t.Logf("reconciler repaired stock %d time(s)", n)
	}
	if last, ok := lastGauge(rf, driftID); !ok || last != 0 {
		t.Errorf("final stock drift = %g (present %t), want a sampled zero after settle", last, ok)
	}
}

func TestPreset8WithoutRepairDrifts(t *testing.T) {
	rf := runPreset8Failover(t, false)
	assertValkeyWritesLost(t, rf)
	var result struct {
		SKUs []struct {
			CacheValue    *int `json:"cache_value"`
			TrueRemaining int  `json:"true_remaining"`
		} `json:"skus"`
	}
	if err := json.Unmarshal(rf.Summary.SimSummary, &result); err != nil || len(result.SKUs) != 1 || result.SKUs[0].CacheValue == nil {
		t.Fatalf("decode SKU cache and SQL truth: %v", err)
	}
	sku := result.SKUs[0]
	t.Logf("final cache stock %d, SQL true remaining %d", *sku.CacheValue, sku.TrueRemaining)
	if *sku.CacheValue == sku.TrueRemaining {
		t.Errorf("cache and SQL truth both show %d without stock repair", sku.TrueRemaining)
	}
}

func TestWorkerCrashDuplicatesOnlyWithoutIdempotency(t *testing.T) {
	scenario := patch(t, defaultScenario(t), map[string]any{
		"/skus/0/stock": 250, "/buyers/count": 150, "/buyers/double_click_prob": 0,
		"/buyers/arrival": map[string]any{"kind": "uniform", "window_ms": 2000},
	})
	for _, idempotent := range []bool{false, true} {
		t.Run(strconv.FormatBool(idempotent), func(t *testing.T) {
			up(t, directCrashDesign(t, idempotent))
			rf, _ := runReal(t, scenario, seed2a)
			if n := sumCounter(rf, `crashes_total{box="worker"}`); n == 0 {
				t.Error("worker did not crash, so the run did not exercise broker redelivery")
			} else {
				t.Logf("observed %d worker crashes", n)
			}
			want := "fail"
			if idempotent {
				want = "pass"
			}
			assertCheckStatus(t, rf, "duplicate_orders", want)
		})
	}
}

func TestPgBouncerTransactionModeRuns(t *testing.T) {
	const pooler = "bouncer"
	design := sweepDesign(t, 4, 2, 32)
	boxes, links := readDesignGraph(t, design)
	boxes = append(boxes, map[string]any{"id": pooler, "kind": "connection_pooler", "flavor": "pgbouncer", "mode": "transaction",
		"pool_size": 10, "max_client_conn": 1000, "pin_prob": 0})
	for _, link := range links {
		if link["from"] == "checkout" && link["role"] == "stock_store" {
			link["to"] = pooler
		}
	}
	links = append(links, map[string]string{"from": pooler, "to": "pg", "role": "upstream"})
	up(t, patch(t, design, map[string]any{"/boxes": boxes, "/links": links}))
	initialWait := poolerWait(t, pooler)
	rf, _ := runReal(t, sweepScenario(t), seed2a)
	assertCheckStatus(t, rf, "oversold", "pass")
	peak, ok := maxGauge(rf, `server_connections{box="bouncer"}`)
	if !ok || peak <= 0 || peak > 10 {
		t.Errorf("peak PgBouncer server connections = %g (present %t), want between 1 and 10", peak, ok)
	}
	if waited := poolerWait(t, pooler) - initialWait; waited <= 0 {
		t.Errorf("PgBouncer reported %d microseconds of client wait across the run, want positive", waited)
	} else {
		t.Logf("PgBouncer: peak %g server connections, %d microseconds of client wait", peak, waited)
	}
}

func TestAsyncConformanceVectorsHoldOnRealInfra(t *testing.T) {
	for _, c := range loadConformanceFile(t, "conformance/flashsale-stores-async.json") {
		t.Run(c.Name, func(t *testing.T) {
			design, err := flashsale.ParseDesign(c.Design)
			if err != nil {
				t.Fatal(err)
			}
			if reasons := design.Unsupported(); len(reasons) != 0 {
				t.Skipf("real-mode limits: %v", reasons)
			}
			if c.Name == "p08-redis-failover" {
				up(t, c.Design)
				traceValkeyFailover(t)
				checkConformanceRun(t, c)
				return
			}
			checkRealConformance(t, c)
		})
	}
}

func assertCheckStatus(t *testing.T, rf engine.RunFile, id, want string) {
	t.Helper()
	if got := check(t, rf, id); got.Status != want {
		t.Errorf("%s = %s (value %g), want %s", id, got.Status, got.Value, want)
	}
}

func runPreset8Failover(t *testing.T, repair bool) engine.RunFile {
	t.Helper()
	// The replica must trail the writes preceding the fault at 500 ms. Schedule a
	// repair after the faults and drift are observed, with purchases still arriving.
	design := patch(t, preset(t, 8), map[string]any{
		"/boxes/3/replication/lag": map[string]any{"kind": "constant", "ns": 750_000_000},
		"/boxes/8/latency":         map[string]any{"kind": "constant", "ns": 1_000_000},
		"/boxes/8/fail_prob":       0,
		"/boxes/9/interval_ms":     1200,
		"/boxes/9/repair_stock":    repair,
	})
	scenario := patch(t, readTestdata(t, "flashsale/scenarios/redis-failover.json"), map[string]any{
		"/skus/0/stock":             80,
		"/buyers/count":             40,
		"/buyers/double_click_prob": 0,
		"/buyers/arrival":           map[string]any{"kind": "uniform", "window_ms": 3000},
	})
	up(t, design)
	traceValkeyFailover(t)
	rf, _ := runReal(t, scenario, seed2a)
	return rf
}

func traceValkeyFailover(t *testing.T) {
	t.Helper()
	h := home(t)
	logValkeyTopology(t, h, "before failover run")
	t.Cleanup(func() {
		if t.Failed() {
			logValkeyTopology(t, h, "after failover run failure")
		}
	})
}

func logValkeyTopology(t *testing.T, h, phase string) {
	t.Helper()
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	state, err := stack.LoadState(h, flashsale.SimID)
	if err != nil || state.Project != project {
		t.Logf("%s: could not read the isolated stack state", phase)
		return
	}
	dc := (docker.Client{Exec: docker.SystemExec}).In(stack.Dir(h, flashsale.SimID))
	containers, err := dc.ComposePs(ctx, project)
	if err != nil {
		t.Logf("%s: could not inspect the isolated stack endpoints", phase)
		return
	}
	eps := stack.Endpoints(containers)
	for _, name := range []string{"kv", "kv-r0"} {
		address := eps[name][6379]
		t.Logf("%s: Valkey %s published endpoint %q, role %s", phase, name, address, valkeyRole(ctx, address, state.Secrets.Valkey))
	}
	proxy := "http://" + eps[flashsale.ToxiproxyService][flashsale.ToxiproxyAPIPort] + "/proxies/" + flashsale.ProxyName("stock_store", "kv")
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, proxy, nil)
	if err != nil {
		return
	}
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Logf("%s: could not read stock proxy upstream", phase)
		return
	}
	defer func() { _ = resp.Body.Close() }()
	var route struct{ Upstream string }
	if err := json.NewDecoder(resp.Body).Decode(&route); err == nil && resp.StatusCode == http.StatusOK {
		t.Logf("%s: stock proxy upstream %s", phase, route.Upstream)
	}
}

func valkeyRole(ctx context.Context, address, password string) string {
	if address == "" {
		return "unpublished"
	}
	client, err := valkey.NewClient(valkey.ClientOption{InitAddress: []string{address}, Password: password,
		ForceSingleClient: true, DisableCache: true, Dialer: net.Dialer{Timeout: time.Second}})
	if err != nil {
		return "unreachable"
	}
	defer client.Close()
	reply, err := client.Do(ctx, client.B().Role().Build()).ToArray()
	if err != nil || len(reply) == 0 {
		return "unavailable"
	}
	role, err := reply[0].ToString()
	if err != nil {
		return "unknown"
	}
	return role
}

func assertValkeyWritesLost(t *testing.T, rf engine.RunFile) {
	t.Helper()
	if rf.LedgerSummary == nil {
		t.Fatal("the failover run did not produce a ledger summary")
	}
	if !slices.ContainsFunc(rf.LedgerSummary.Faults, func(fault engine.AppliedFault) bool {
		return fault.Kind == "failover" && fault.Role == "stock_store" && fault.Error == ""
	}) {
		t.Errorf("the run did not record a successful Valkey failover: %+v", rf.LedgerSummary.Faults)
	}
	if n := sumCounter(rf, `failover_lost_writes_total{box="kv"}`); n == 0 {
		t.Error("failover reported zero lost stock writes")
	} else {
		t.Logf("failover lost %d stock writes", n)
	}
}

func readDesignGraph(t *testing.T, raw []byte) ([]map[string]any, []map[string]string) {
	t.Helper()
	var graph struct {
		Boxes []map[string]any    `json:"boxes"`
		Links []map[string]string `json:"links"`
	}
	d := json.NewDecoder(bytes.NewReader(raw))
	d.UseNumber()
	if err := d.Decode(&graph); err != nil {
		t.Fatal(err)
	}
	return graph.Boxes, graph.Links
}

func directCrashDesign(t *testing.T, idempotent bool) []byte {
	t.Helper()
	base := preset(t, 8)
	boxes, links := readDesignGraph(t, base)
	for _, box := range boxes {
		if box["id"] == "worker" {
			box["crash_prob"] = 0.2
			box["idempotent"] = idempotent
			box["restart_ms"] = 100
		}
	}
	boxes = slices.DeleteFunc(boxes, func(box map[string]any) bool { return box["id"] == "relay" })
	links = slices.DeleteFunc(links, func(link map[string]string) bool {
		return link["from"] == "relay" || (link["from"] == "checkout" && link["role"] == "order_store")
	})
	links = append(links, map[string]string{"from": "checkout", "to": "orders", "role": "queue_producer"})
	return patch(t, base, map[string]any{"/boxes": boxes, "/links": links})
}

func lockWaiters(t *testing.T) func() int {
	t.Helper()
	state, address := stackService(t, "pg")
	ctx, cancelConnect := context.WithTimeout(t.Context(), 5*time.Second)
	conn, err := pgx.Connect(ctx, flashsale.SuperDSN(address, state.Secrets.PGSuper))
	cancelConnect()
	if err != nil {
		t.Fatal("cannot connect to PostgreSQL for lock observation")
	}
	ctx, cancel := context.WithCancel(t.Context())
	var peak int
	var pollErr error
	done := make(chan struct{})
	go func() {
		defer close(done)
		tick := time.NewTicker(100 * time.Millisecond)
		defer tick.Stop()
		for {
			var count int
			if err := conn.QueryRow(ctx, "SELECT count(*) FROM pg_stat_activity WHERE wait_event_type = 'Lock'").Scan(&count); err != nil {
				if ctx.Err() == nil {
					pollErr = err
				}
				return
			}
			peak = max(peak, count)
			select {
			case <-ctx.Done():
				return
			case <-tick.C:
			}
		}
	}()
	stop := sync.OnceValue(func() int {
		cancel()
		<-done
		closeCtx, closeCancel := context.WithTimeout(context.Background(), time.Second)
		defer closeCancel()
		_ = conn.Close(closeCtx)
		if pollErr != nil {
			t.Error("PostgreSQL lock observation failed")
		}
		return peak
	})
	t.Cleanup(func() { stop() })
	return stop
}

func stackService(t *testing.T, service string) (stack.State, string) {
	t.Helper()
	h := home(t)
	state, err := stack.LoadState(h, flashsale.SimID)
	if err != nil || state.Project != project {
		t.Fatal("could not load the suite's isolated stack state")
	}
	dc := (docker.Client{Exec: docker.SystemExec}).In(stack.Dir(h, flashsale.SimID))
	ctx, cancel := context.WithTimeout(t.Context(), 10*time.Second)
	defer cancel()
	containers, err := dc.ComposePs(ctx, project)
	if err != nil {
		t.Fatalf("could not inspect the suite's stack: %v", err)
	}
	address := stack.Endpoints(containers)[service][5432]
	if address == "" {
		t.Fatalf("%s has no published PostgreSQL-protocol endpoint", service)
	}
	return state, address
}

func poolerWait(t *testing.T, pooler string) int64 {
	t.Helper()
	state, address := stackService(t, pooler)
	dsn := url.URL{Scheme: "postgres", User: url.UserPassword("failcraft_app", state.Secrets.PGApp), Host: address,
		Path: "/pgbouncer", RawQuery: "sslmode=disable"}
	config, err := pgx.ParseConfig(dsn.String())
	if err != nil {
		t.Fatal("invalid PgBouncer console connection configuration")
	}
	config.DefaultQueryExecMode = pgx.QueryExecModeSimpleProtocol
	ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
	defer cancel()
	conn, err := pgx.ConnectConfig(ctx, config)
	if err != nil {
		t.Fatal("cannot connect to the PgBouncer console")
	}
	defer func() { _ = conn.Close(context.WithoutCancel(ctx)) }()
	rows, err := conn.Query(ctx, "SHOW STATS")
	if err != nil {
		t.Fatal("could not read PgBouncer statistics")
	}
	defer rows.Close()
	var database string
	var wait int64
	var hasWait bool
	fields := rows.FieldDescriptions()
	dest := make([]any, len(fields))
	for i, field := range fields {
		switch field.Name {
		case "database":
			dest[i] = &database
		case "total_wait_time":
			dest[i] = &wait
			hasWait = true
		}
	}
	if !hasWait {
		t.Fatal("PgBouncer did not expose total_wait_time")
	}
	for rows.Next() {
		if err := rows.Scan(dest...); err != nil {
			t.Fatalf("decode PgBouncer statistics: %v", err)
		}
		if database == "failcraft" {
			return wait
		}
	}
	if err := rows.Err(); err != nil {
		t.Fatalf("read PgBouncer statistics: %v", err)
	}
	return 0 // The console can report no application pool before the first transaction.
}
