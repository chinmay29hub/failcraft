//go:build integration

package checkout

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"slices"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/jackc/pgx/v5"

	"github.com/chinmay29hub/failcraft/services/internal/dist"
	"github.com/chinmay29hub/failcraft/services/internal/fakepay"
	"github.com/chinmay29hub/failcraft/services/internal/svc"
	"github.com/chinmay29hub/failcraft/services/internal/testpg"
)

// srv is one checkout Server over a fresh Postgres (env.app is the server's pool) and, when
// linked, a fakepay at payURL.
type srv struct {
	env
	url, payURL string
}

var reqIDs atomic.Uint64

func testConfig() Config {
	return Config{BoxID: "checkout", Replica: 1, Checkout: CheckoutBox{
		Replicas: 1, ThreadsPerReplica: 64, PoolSize: 32,
		AppTime:           dist.Dist{Kind: "constant", Ns: 1_000_000},
		PerUserLimitCheck: "none",
		DBTimeoutMS:       1000,
		Retry:             RetryPolicy{MaxAttempts: 3, Backoff: Backoff{Kind: "full_jitter", BaseMS: 5, CapMS: 50}},
	}, Store: StoreLink{BoxID: "pg", Strategy: json.RawMessage(`{"kind":"naive_rmw"}`), Isolation: "read_committed"}}
}

func payCfg(latencyMS uint64, failProb float64) *fakepay.Config {
	return &fakepay.Config{BoxID: "pay", Latency: dist.Dist{Kind: "constant", Ns: latencyMS * 1_000_000}, FailProb: failProb}
}

// start seeds sku with stock, links a fakepay when pay is set (cfg.Payment's timeout_ms, default
// 1000) and serves a warmed Server.
func start(t *testing.T, cfg Config, stock int64, pay *fakepay.Config) srv {
	t.Helper()
	return startWrapped(t, cfg, stock, pay, nil)
}

// startWrapped is start with fakepay's handler wrapped by wrap (nil: unwrapped).
func startWrapped(t *testing.T, cfg Config, stock int64, pay *fakepay.Config, wrap func(http.Handler) http.Handler) srv {
	t.Helper()
	superDSN, appDSN := testpg.Start(t, 40)
	v := srv{env: env{super: newPool(t, superDSN, 2)}}
	v.seed(t, sku, stock, nil)
	if pay != nil {
		h := fakepay.New(*pay).Handler()
		if wrap != nil {
			h = wrap(h)
		}
		ps := httptest.NewServer(h)
		t.Cleanup(ps.Close)
		link := PaymentLink{BoxID: "pay", TimeoutMS: 1000}
		if cfg.Payment != nil {
			link = *cfg.Payment
		}
		link.URL, v.payURL = ps.URL, ps.URL
		cfg.Payment = &link
	}
	s, err := NewServer(t.Context(), cfg, appDSN)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(s.Close)
	v.app = s.pool
	v.warm(t)
	hs := httptest.NewServer(s.Handler())
	t.Cleanup(hs.Close)
	v.url = hs.URL
	return v
}

func send(ctx context.Context, url, key, reqID, attempt, body string) (*http.Response, error) {
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, url+"/checkout", strings.NewReader(body))
	if err != nil {
		return nil, err
	}
	req.Header.Set("Content-Type", "application/json")
	for k, v := range map[string]string{"Idempotency-Key": key, "X-Request-Id": reqID, "X-Attempt": attempt} {
		if v != "" {
			req.Header.Set(k, v)
		}
	}
	return http.DefaultClient.Do(req)
}

// buy posts a qty-1 checkout for buyer under key; safe to call from goroutines.
func (v srv) buy(t *testing.T, key string, buyer uint32) (int, reply, string) {
	resp, err := send(context.Background(), v.url, key, strconv.FormatUint(reqIDs.Add(1), 10), "1",
		fmt.Sprintf(`{"buyer":%d,"sku":%q,"qty":1}`, buyer, sku))
	if err != nil {
		t.Error(err)
		return 0, reply{}, ""
	}
	defer func() { _ = resp.Body.Close() }()
	raw, err := io.ReadAll(resp.Body)
	var r reply
	if err == nil {
		err = json.Unmarshal(raw, &r)
	}
	if err != nil {
		t.Errorf("status %d body %q: %v", resp.StatusCode, raw, err)
	}
	return resp.StatusCode, r, string(raw)
}

// buyAll runs n buys at once (buyer i+1, key k<i>) and returns their replies as Results.
func (v srv) buyAll(t *testing.T, n uint32) []Result {
	out := make([]Result, n)
	gate := make(chan struct{})
	var wg sync.WaitGroup
	for i := range n {
		wg.Go(func() {
			<-gate
			_, r, _ := v.buy(t, fmt.Sprintf("k%d", i), i+1)
			out[i] = Result{Outcome: r.Outcome, Order: r.OrderID, Code: r.Code}
		})
	}
	close(gate)
	wg.Wait()
	return out
}

func getJSON(t *testing.T, method, url string, v any) {
	t.Helper()
	req, err := http.NewRequestWithContext(t.Context(), method, url, nil)
	if err != nil {
		t.Fatal(err)
	}
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = resp.Body.Close() }()
	if err := json.NewDecoder(resp.Body).Decode(v); err != nil || resp.StatusCode != http.StatusOK {
		t.Fatalf("%s %s: %d, %v", method, url, resp.StatusCode, err)
	}
}

func (v srv) drain(t *testing.T) svc.Drained {
	t.Helper()
	var d svc.Drained
	getJSON(t, http.MethodPost, v.url+"/admin/metrics/drain", &d)
	return d
}

func (v srv) orders(t *testing.T, where string, args ...any) int64 {
	t.Helper()
	return v.num(t, "SELECT count(*) FROM orders WHERE "+where, args...)
}

const (
	retriesID = `retries_total{box="checkout"}`
	queueID   = `queue_depth{box="checkout"}`
)

func TestSellsAndConfirms(t *testing.T) {
	v := start(t, testConfig(), 3, payCfg(1, 0))
	seen := map[uint64]bool{}
	for i := range 3 {
		code, r, raw := v.buy(t, fmt.Sprintf("k%d", i), uint32(i+1))
		if code != http.StatusOK || r.Outcome != "ok" || r.OrderID == 0 || seen[r.OrderID] {
			t.Fatalf("buy %d: %d %s", i, code, raw)
		}
		seen[r.OrderID] = true
		if st := v.state(t, r.OrderID); st.status != "confirmed" || !strings.HasPrefix(st.paymentID, "pay_") {
			t.Errorf("order %d row %+v, want confirmed with a payment id", r.OrderID, st)
		}
	}
	if stock := v.stock(t); stock != 0 {
		t.Errorf("stock %d, want 0", stock)
	}
}

func TestSoldOutIs409(t *testing.T) {
	v := start(t, testConfig(), 1, nil)
	if code, r, raw := v.buy(t, "k1", 1); code != http.StatusOK || r.Outcome != "ok" {
		t.Fatalf("first: %d %s", code, raw)
	}
	if code, _, raw := v.buy(t, "k2", 2); code != http.StatusConflict || raw != `{"outcome":"sold_out"}`+"\n" {
		t.Fatalf("second: %d %q, want 409 sold_out", code, raw)
	}
}

func TestDeclineRestoresStock(t *testing.T) {
	v := start(t, testConfig(), 2, payCfg(1, 1))
	code, r, raw := v.buy(t, "k1", 1)
	if code != http.StatusPaymentRequired || r.Outcome != "payment_failed" || r.OrderID == 0 {
		t.Fatalf("%d %s, want 402 payment_failed with an order id", code, raw)
	}
	if st, stock := v.state(t, r.OrderID), v.stock(t); st.status != "cancelled" || stock != 2 {
		t.Errorf("row %+v, stock %d; want cancelled and 2", st, stock)
	}
}

func TestPaymentTimeoutIsUnknownOutcome(t *testing.T) {
	cfg := testConfig()
	cfg.Payment = &PaymentLink{TimeoutMS: 100}
	v := start(t, cfg, 2, payCfg(300, 0))
	t0 := time.Now()
	code, r, raw := v.buy(t, "k1", 1)
	if code != http.StatusPaymentRequired || r.Outcome != "payment_failed" || r.OrderID == 0 {
		t.Fatalf("%d %s, want 402 payment_failed with an order id", code, raw)
	}
	if took := time.Since(t0); took > 250*time.Millisecond {
		t.Errorf("took %v, want the 100 ms payment timeout", took)
	}
	if st, stock := v.state(t, r.OrderID), v.stock(t); st.status != "cancelled" || stock != 2 {
		t.Errorf("row %+v, stock %d; want cancelled and 2", st, stock)
	}
	time.Sleep(400 * time.Millisecond)
	var snap struct {
		Payments []struct {
			Order  uint64 `json:"order"`
			Status string `json:"status"`
			Key    string `json:"key"`
		} `json:"payments"`
	}
	getJSON(t, http.MethodGet, v.payURL+"/admin/snapshot", &snap)
	if len(snap.Payments) != 1 || snap.Payments[0].Order != r.OrderID || snap.Payments[0].Status != "captured" ||
		snap.Payments[0].Key != fmt.Sprintf("order-%d", r.OrderID) {
		t.Errorf("fakepay payments %+v, want one captured for order %d", snap.Payments, r.OrderID)
	}
}

func TestIdempotentReplay(t *testing.T) {
	cfg := testConfig()
	cfg.Checkout.Idempotency = true
	v := start(t, cfg, 5, payCfg(1, 0))
	code1, r, raw1 := v.buy(t, "same", 1)
	code2, _, raw2 := v.buy(t, "same", 1)
	if code1 != http.StatusOK || r.Outcome != "ok" || code2 != code1 || raw2 != raw1 {
		t.Fatalf("first %d %q, second %d %q; want the same 200 ok twice", code1, raw1, code2, raw2)
	}
	if n := v.orders(t, "true"); n != 1 {
		t.Errorf("%d orders, want 1", n)
	}
}

func TestIdempotencyOffDuplicates(t *testing.T) {
	v := start(t, testConfig(), 5, nil)
	for i := range 2 {
		if code, _, raw := v.buy(t, "same", 1); code != http.StatusOK {
			t.Fatalf("buy %d: %d %s", i, code, raw)
		}
	}
	if n := v.orders(t, "key = $1", "same"); n != 2 {
		t.Errorf("%d orders with the key, want 2", n)
	}
}

func TestInFlightDuplicateWaits(t *testing.T) {
	cfg := testConfig()
	cfg.Checkout.Idempotency = true
	v := start(t, cfg, 5, payCfg(200, 0))
	var codes [2]int
	var rs [2]reply
	var wg sync.WaitGroup
	for i := range 2 {
		wg.Go(func() { codes[i], rs[i], _ = v.buy(t, "same", 1) })
	}
	wg.Wait()
	if codes != [2]int{200, 200} || rs[0].Outcome != "ok" || rs[0] != rs[1] {
		t.Fatalf("codes %v replies %+v; want both 200 ok with one order id", codes, rs)
	}
	if n := v.orders(t, "true"); n != 1 {
		t.Errorf("%d orders, want 1", n)
	}
}

func TestErrorOutcomeIsNotReplayed(t *testing.T) {
	cfg := testConfig()
	cfg.Checkout.Idempotency = true
	cfg.Checkout.DBTimeoutMS = 50
	cfg.Checkout.Retry.MaxAttempts = 1
	v := start(t, cfg, 5, nil)
	holder, err := v.super.Begin(t.Context())
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = holder.Rollback(t.Context()) }()
	if _, err := holder.Exec(t.Context(), "SELECT stock FROM skus WHERE id = $1 FOR UPDATE", sku); err != nil {
		t.Fatal(err)
	}
	if code, r, raw := v.buy(t, "k1", 1); code != http.StatusServiceUnavailable || r.Outcome != "error" {
		t.Fatalf("while locked: %d %s, want 503 error", code, raw)
	}
	if err := holder.Rollback(t.Context()); err != nil {
		t.Fatal(err)
	}
	if n := v.num(t, "SELECT count(*) FROM idempotency_keys"); n != 0 {
		t.Errorf("%d idempotency keys after the error, want 0", n)
	}
	if code, r, raw := v.buy(t, "k1", 1); code != http.StatusOK || r.Outcome != "ok" {
		t.Fatalf("after release: %d %s, want 200 ok (re-executed)", code, raw)
	}
}

// TestFinishRetriesUntilStored: a row lock on the key makes the finish write time out; it is retried
// until it lands, so the key ends done instead of in flight for good.
func TestFinishRetriesUntilStored(t *testing.T) {
	cfg := testConfig()
	cfg.Checkout.Idempotency = true
	cfg.Checkout.DBTimeoutMS = 50
	v := start(t, cfg, 5, payCfg(200, 0))
	done := make(chan int, 1)
	go func() { code, _, _ := v.buy(t, "held", 1); done <- code }()
	holder, err := v.super.Begin(t.Context())
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = holder.Rollback(t.Context()) }()
	for st := ""; st != "in_flight"; { // lock the key while its owner is still paying
		err := holder.QueryRow(t.Context(), "SELECT status FROM idempotency_keys WHERE key = 'held' FOR UPDATE").Scan(&st)
		if err != nil && !errors.Is(err, pgx.ErrNoRows) {
			t.Fatal(err)
		}
		if st != "" && st != "in_flight" {
			t.Fatalf("key %q before the lock, want in_flight", st)
		}
	}
	time.Sleep(400 * time.Millisecond) // payment 200 ms, then several 50 ms finish tries fail on the lock
	select {
	case code := <-done:
		t.Fatalf("answered %d while the key was locked; finish gave up", code)
	default:
	}
	if err := holder.Rollback(t.Context()); err != nil {
		t.Fatal(err)
	}
	if code := <-done; code != http.StatusOK {
		t.Fatalf("got %d, want 200", code)
	}
	if n := v.num(t, "SELECT count(*) FROM idempotency_keys WHERE key = 'held' AND status = 'done' AND http_status = 200"); n != 1 {
		t.Errorf("%d done keys, want 1", n)
	}
}

func TestClientAbortDoesNotStopWork(t *testing.T) {
	cfg := testConfig()
	cfg.Checkout.AppTime = dist.Dist{Kind: "constant", Ns: uint64(100 * time.Millisecond)}
	v := start(t, cfg, 5, payCfg(1, 0))
	ctx, cancel := context.WithTimeout(t.Context(), 10*time.Millisecond)
	defer cancel()
	if resp, err := send(ctx, v.url, "abort", "1", "1", fmt.Sprintf(`{"buyer":1,"sku":%q,"qty":1}`, sku)); err == nil {
		_ = resp.Body.Close()
		t.Fatalf("got %d, want the client to give up", resp.StatusCode)
	}
	time.Sleep(300 * time.Millisecond)
	if n := v.orders(t, "key = $1 AND status = 'confirmed'", "abort"); n != 1 {
		t.Errorf("%d confirmed orders for the aborted request, want 1", n)
	}
}

// The CLI waits on /admin/snapshot's inflight before it judges or resets: it must count the requests on a
// thread and those queued for one, also after their clients gave up.
func TestSnapshotCountsWorkStillInFlight(t *testing.T) {
	cfg := testConfig()
	cfg.Checkout.ThreadsPerReplica = 1
	cfg.Checkout.PoolSize = 1
	cfg.Checkout.AppTime = dist.Dist{Kind: "constant", Ns: uint64(100 * time.Millisecond)}
	cfg.Store.Strategy = json.RawMessage(`{"kind":"conditional_update"}`)
	v := start(t, cfg, 5, nil)
	inflight := func() int {
		var s struct {
			Inflight int `json:"inflight"`
		}
		getJSON(t, http.MethodGet, v.url+"/admin/snapshot", &s)
		return s.Inflight
	}
	if n := inflight(); n != 0 {
		t.Fatalf("idle: inflight %d", n)
	}
	ctx, cancel := context.WithTimeout(t.Context(), 20*time.Millisecond)
	defer cancel()
	var wg sync.WaitGroup
	for i := range 3 {
		wg.Go(func() {
			body := fmt.Sprintf(`{"buyer":%d,"sku":%q,"qty":1}`, i+1, sku)
			if resp, err := send(ctx, v.url, fmt.Sprintf("gone%d", i), strconv.Itoa(i+1), "1", body); err == nil {
				_ = resp.Body.Close()
			}
		})
	}
	wg.Wait() // every client gave up after 20 ms; the work takes 3 x 100 ms
	if n := inflight(); n != 3 {
		t.Fatalf("after the clients gave up: inflight %d, want 3 (1 on the thread, 2 queued)", n)
	}
	deadline := time.Now().Add(3 * time.Second)
	for inflight() != 0 {
		if time.Now().After(deadline) {
			t.Fatal("inflight never went back to 0")
		}
		time.Sleep(20 * time.Millisecond)
	}
	if n := v.orders(t, "key LIKE 'gone%'"); n != 3 {
		t.Errorf("%d orders, want the 3 abandoned requests done", n)
	}
}

// TestThreadQueueIsFIFO: with one thread, 3 requests sent 5 ms apart finish in order, each one solo
// service time b (≈ the 50 ms app time; b ≤ 75 ms, so nothing sleeps before the transaction) after
// the previous, ± 25 ms. Timing on a shared machine is noisy, so the best of 3 rounds counts.
func TestThreadQueueIsFIFO(t *testing.T) {
	cfg := testConfig()
	cfg.Checkout.ThreadsPerReplica = 1
	cfg.Checkout.PoolSize = 1
	cfg.Checkout.AppTime = dist.Dist{Kind: "constant", Ns: uint64(50 * time.Millisecond)}
	cfg.Store.Strategy = json.RawMessage(`{"kind":"conditional_update"}`)
	v := start(t, cfg, 20, nil)
	const tol = 25 * time.Millisecond
	for round := range 3 {
		t0 := time.Now()
		if code, _, raw := v.buy(t, fmt.Sprintf("solo%d", round), 99); code != http.StatusOK {
			t.Fatalf("solo: %d %s", code, raw)
		}
		b := time.Since(t0)
		var done [3]time.Duration
		var wg sync.WaitGroup
		t0 = time.Now()
		for i := range uint32(3) {
			time.Sleep(time.Until(t0.Add(time.Duration(i) * 5 * time.Millisecond)))
			wg.Go(func() {
				if code, _, raw := v.buy(t, fmt.Sprintf("r%dk%d", round, i), i+1); code != http.StatusOK {
					t.Errorf("buy %d: %d %s", i, code, raw)
				}
				done[i] = time.Since(t0)
			})
		}
		time.Sleep(time.Until(t0.Add(25 * time.Millisecond)))
		depth := v.drain(t).Gauges[queueID]
		wg.Wait()
		if after := v.drain(t).Gauges[queueID]; depth < 1 || after != 0 {
			t.Fatalf("%s = %v mid-run and %v after; want ≥ 1 and 0", queueID, depth, after)
		}
		ok := b <= 50*time.Millisecond+tol
		for i, prev := 0, time.Duration(0); i < 3; i++ {
			gap := done[i] - prev
			ok = ok && gap >= b-tol && gap <= b+tol
			prev = done[i]
		}
		if ok {
			return
		}
		t.Logf("round %d: solo %v, finishes %v", round, b, done)
	}
	t.Error("no round finished one solo service time apart ± 25ms (see the rounds above)")
}

func TestDBRetryOn40001(t *testing.T) {
	cfg := testConfig()
	cfg.Checkout.AppTime = dist.Dist{Kind: "constant", Ns: uint64(2 * time.Millisecond)}
	cfg.Store.Isolation = "repeatable_read"
	v := start(t, cfg, 1000, nil)
	got := tally(t, v.buyAll(t, 50))
	allow(t, got, "ok", "error/40001")
	d := v.drain(t)
	if d.Counters[retriesID] == 0 || d.Counters[`errors_total{box="checkout",code="40001"}`] == 0 {
		t.Errorf("counters %v, want retries and 40001 errors", d.Counters)
	}
}

func TestOptimisticConflictsReRun(t *testing.T) {
	cfg := testConfig()
	cfg.Checkout.AppTime = dist.Dist{Kind: "constant", Ns: uint64(2 * time.Millisecond)}
	cfg.Store.Strategy = json.RawMessage(`{"kind":"optimistic","max_retries":3}`)
	v := start(t, cfg, 50, nil)
	got := tally(t, v.buyAll(t, 50))
	allow(t, got, "ok", "sold_out", "error/conflict")
	d := v.drain(t)
	if d.Counters[retriesID] == 0 {
		t.Errorf("counters %v, want optimistic re-runs", d.Counters)
	}
	if n, ok := d.Counters[`errors_total{box="checkout",code="conflict"}`]; ok {
		t.Errorf("errors_total counts conflict (%d), want no such label", n)
	}
	if confirmed, stock := v.orders(t, "status = 'confirmed'"), v.stock(t); confirmed != 50-stock || int(confirmed) != got["ok"] {
		t.Errorf("%d confirmed orders, %d ok replies, stock %d; want confirmed = ok = 50 - stock", confirmed, got["ok"], stock)
	}
}

func TestDrainUsesSharedIDs(t *testing.T) {
	v := start(t, testConfig(), 5, nil)
	if code, _, raw := v.buy(t, "k1", 1); code != http.StatusOK {
		t.Fatalf("%d %s", code, raw)
	}
	d := v.drain(t)
	for _, id := range []string{`requests_total{box="checkout",outcome="ok"}`, `orders_confirmed_total{sku="sku-0"}`} {
		if d.Counters[id] != 1 {
			t.Errorf("counters %v, want %s = 1", d.Counters, id)
		}
	}
	if d.Histograms[`pool_wait_ns{box="checkout"}`] == "" {
		t.Errorf("histograms %v, want pool_wait_ns", d.Histograms)
	}
	if g, ok := d.Gauges[queueID]; !ok || g != 0 {
		t.Errorf("gauges %v, want %s = 0", d.Gauges, queueID)
	}
}

func TestBadRequests(t *testing.T) {
	v := start(t, testConfig(), 5, nil)
	body := fmt.Sprintf(`{"buyer":1,"sku":%q,"qty":1}`, sku)
	for name, c := range map[string]struct{ key, reqID, body string }{
		"missing key":        {"", "1", body},
		"key with spaces":    {"a b", "1", body},
		"unknown body field": {"k", "1", fmt.Sprintf(`{"buyer":1,"sku":%q,"qty":1,"x":1}`, sku)},
		"qty 0":              {"k", "1", fmt.Sprintf(`{"buyer":1,"sku":%q,"qty":0}`, sku)},
		"request id 0":       {"k", "0", body},
	} {
		resp, err := send(t.Context(), v.url, c.key, c.reqID, "1", c.body)
		if err != nil {
			t.Fatal(err)
		}
		raw, _ := io.ReadAll(resp.Body)
		_ = resp.Body.Close()
		if resp.StatusCode != http.StatusBadRequest || string(raw) != `{"outcome":"error","code":"bad_request"}`+"\n" {
			t.Errorf("%s: %d %s, want 400 bad_request", name, resp.StatusCode, raw)
		}
	}
	if n := v.orders(t, "true"); n != 0 {
		t.Errorf("%d orders, want 0", n)
	}
}

// --- P6b: payment retries, pending, status checks ---

func postJSON(t *testing.T, url, body string) {
	t.Helper()
	req, err := http.NewRequestWithContext(t.Context(), http.MethodPost, url, strings.NewReader(body))
	if err != nil {
		t.Fatal(err)
	}
	req.Header.Set("Content-Type", "application/json")
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	raw, _ := io.ReadAll(resp.Body)
	_ = resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		t.Fatalf("POST %s %s: %d %s", url, body, resp.StatusCode, raw)
	}
}

func (v srv) outstanding(t *testing.T) int64 {
	t.Helper()
	var b struct {
		Outstanding int64 `json:"outstanding"`
	}
	getJSON(t, http.MethodGet, v.url+"/admin/background", &b)
	return b.Outstanding
}

// eventually polls cond every 10 ms until it holds, failing after within.
func eventually(t *testing.T, within time.Duration, what string, cond func() bool) {
	t.Helper()
	deadline := time.Now().Add(within)
	for !cond() {
		if time.Now().After(deadline) {
			t.Fatalf("not within %v: %s", within, what)
		}
		time.Sleep(10 * time.Millisecond)
	}
}

func pendingPay(settleMS uint64, failProb float64) *fakepay.Config {
	p := payCfg(1, 0)
	p.Pending = fakepay.Pending{Kind: "on", Prob: 1, Settle: dist.Dist{Kind: "constant", Ns: settleMS * 1_000_000}, SettleFailProb: failProb}
	return p
}

func withChecks(sc StatusCheck) Config {
	cfg := testConfig()
	cfg.Payment = &PaymentLink{TimeoutMS: 1000, StatusCheck: &sc}
	return cfg
}

// countGets wraps fakepay and counts its status checks (GET /v1/payments/{id}).
func countGets(n *atomic.Int64) func(http.Handler) http.Handler {
	return func(h http.Handler) http.Handler {
		return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			if r.Method == http.MethodGet && strings.HasPrefix(r.URL.Path, "/v1/payments/") {
				n.Add(1)
			}
			h.ServeHTTP(w, r)
		})
	}
}

func TestStored500IsRetriedThenRestored(t *testing.T) {
	cfg := testConfig()
	cfg.Checkout.PaymentRetry = &RetryPolicy{MaxAttempts: 3, Backoff: Backoff{Kind: "fixed", MS: 10}}
	pay := payCfg(1, 0)
	pay.ErrorProb = 1
	v := start(t, cfg, 2, pay)
	code, r, raw := v.buy(t, "k1", 1)
	if code != http.StatusPaymentRequired || r.Outcome != "payment_failed" || r.OrderID == 0 {
		t.Fatalf("%d %s, want 402 payment_failed with an order id", code, raw)
	}
	var d svc.Drained
	getJSON(t, http.MethodPost, v.payURL+"/admin/metrics/drain", &d)
	if n := d.Counters[`requests_total{box="pay",outcome="replay"}`]; n != 2 {
		t.Errorf("fakepay counters %v, want 2 replays", d.Counters)
	}
	if st, stock := v.state(t, r.OrderID), v.stock(t); st.status != "cancelled" || stock != 2 {
		t.Errorf("row %+v, stock %d; want cancelled and 2", st, stock)
	}
}

func TestRateLimitIsRetried(t *testing.T) {
	cfg := testConfig()
	cfg.Checkout.PaymentRetry = &RetryPolicy{MaxAttempts: 5, Backoff: Backoff{Kind: "fixed", MS: 1100}}
	pay := payCfg(1, 0)
	pay.RateLimitPerS = 1
	v := start(t, cfg, 5, pay)
	for i, r := range v.buyAll(t, 2) {
		if r.Outcome != "ok" {
			t.Errorf("buyer %d: %+v, want ok", i+1, r)
		}
	}
	var d svc.Drained
	getJSON(t, http.MethodPost, v.payURL+"/admin/metrics/drain", &d)
	if d.Counters[`requests_total{box="pay",outcome="rate_limited"}`] == 0 {
		t.Errorf("fakepay counters %v, want a 429 that was retried", d.Counters)
	}
	if n := v.orders(t, "status = 'confirmed'"); n != 2 {
		t.Errorf("%d confirmed orders, want 2", n)
	}
}

func TestUnknownOutcomeReplayConfirms(t *testing.T) {
	cfg := testConfig()
	cfg.Checkout.PaymentRetry = &RetryPolicy{MaxAttempts: 2, Backoff: Backoff{Kind: "none"}}
	var calls atomic.Int64
	v := startWrapped(t, cfg, 2, payCfg(1, 0), func(h http.Handler) http.Handler {
		return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			h.ServeHTTP(w, r)
			if r.Method == http.MethodPost && r.URL.Path == "/v1/payments" && calls.Add(1) == 1 {
				rec := httptest.NewRecorder() // the first call dropped its connection: turn the knob off
				h.ServeHTTP(rec, httptest.NewRequestWithContext(r.Context(), http.MethodPost, "/admin/config",
					strings.NewReader(`{"unknown_outcome_prob":0}`)))
				if rec.Code != http.StatusOK {
					t.Errorf("config: %d %s", rec.Code, rec.Body)
				}
			}
		})
	})
	postJSON(t, v.payURL+"/admin/config", `{"unknown_outcome_prob":1}`)
	code, r, raw := v.buy(t, "k1", 1)
	if code != http.StatusOK || r.Outcome != "ok" {
		t.Fatalf("%d %s, want 200 ok after the replay", code, raw)
	}
	var snap struct {
		Payments []struct {
			ID     string `json:"id"`
			Status string `json:"status"`
		} `json:"payments"`
	}
	getJSON(t, http.MethodGet, v.payURL+"/admin/snapshot", &snap)
	if len(snap.Payments) != 1 || snap.Payments[0].Status != "captured" {
		t.Fatalf("fakepay payments %+v, want one captured", snap.Payments)
	}
	if st := v.state(t, r.OrderID); st.status != "confirmed" || st.paymentID != snap.Payments[0].ID {
		t.Errorf("row %+v, want confirmed with %s", st, snap.Payments[0].ID)
	}
	var d svc.Drained
	getJSON(t, http.MethodPost, v.payURL+"/admin/metrics/drain", &d)
	if d.Counters[`requests_total{box="pay",outcome="unknown"}`] != 1 || d.Counters[`requests_total{box="pay",outcome="replay"}`] != 1 {
		t.Errorf("fakepay counters %v, want 1 unknown and 1 replay", d.Counters)
	}
}

func TestPendingAnswers202(t *testing.T) {
	v := start(t, testConfig(), 3, pendingPay(3_600_000, 0))
	code, r, raw := v.buy(t, "k1", 1)
	if code != http.StatusAccepted || r.Outcome != "pending" || r.OrderID == 0 {
		t.Fatalf("%d %s, want 202 pending with an order id", code, raw)
	}
	if st, stock := v.state(t, r.OrderID), v.stock(t); st.status != "pending" || stock != 2 {
		t.Errorf("row %+v, stock %d; want pending and 2", st, stock)
	}
	if n := v.drain(t).Counters[`requests_total{box="checkout",outcome="pending"}`]; n != 1 {
		t.Errorf("pending requests %d, want 1", n)
	}
	if n := v.outstanding(t); n != 0 {
		t.Errorf("outstanding %d without status_check, want 0", n)
	}
}

func TestStatusCheckConfirms(t *testing.T) {
	v := start(t, withChecks(StatusCheck{FirstAfterMS: 150, IntervalMS: 100, MaxChecks: 3}), 3, pendingPay(100, 0))
	code, r, raw := v.buy(t, "k1", 1)
	if code != http.StatusAccepted || r.Outcome != "pending" {
		t.Fatalf("%d %s, want 202 pending", code, raw)
	}
	if n := v.outstanding(t); n != 1 {
		t.Errorf("outstanding %d right after the reply, want 1", n)
	}
	eventually(t, time.Second, "order confirmed", func() bool { return v.state(t, r.OrderID).status == "confirmed" })
	if st := v.state(t, r.OrderID); !strings.HasPrefix(st.paymentID, "pay_") {
		t.Errorf("row %+v, want a payment id", st)
	}
	eventually(t, time.Second, "outstanding 0", func() bool { return v.outstanding(t) == 0 })
	if stock := v.stock(t); stock != 2 {
		t.Errorf("stock %d, want 2", stock)
	}
}

func TestStatusCheckRestoresDeclined(t *testing.T) {
	v := start(t, withChecks(StatusCheck{FirstAfterMS: 150, IntervalMS: 100, MaxChecks: 3}), 3, pendingPay(100, 1))
	code, r, raw := v.buy(t, "k1", 1)
	if code != http.StatusAccepted || r.Outcome != "pending" {
		t.Fatalf("%d %s, want 202 pending", code, raw)
	}
	eventually(t, time.Second, "order cancelled", func() bool { return v.state(t, r.OrderID).status == "cancelled" })
	if stock := v.stock(t); stock != 3 {
		t.Errorf("stock %d, want 3 (restored)", stock)
	}
	eventually(t, time.Second, "outstanding 0", func() bool { return v.outstanding(t) == 0 })
}

func TestStatusCheckGivesUp(t *testing.T) {
	var gets atomic.Int64
	v := startWrapped(t, withChecks(StatusCheck{FirstAfterMS: 50, IntervalMS: 50, MaxChecks: 2}), 3,
		pendingPay(3_600_000, 0), countGets(&gets))
	code, r, raw := v.buy(t, "k1", 1)
	if code != http.StatusAccepted || r.Outcome != "pending" {
		t.Fatalf("%d %s, want 202 pending", code, raw)
	}
	eventually(t, time.Second, "outstanding 0", func() bool { return v.outstanding(t) == 0 })
	time.Sleep(150 * time.Millisecond) // a third check would land here
	if n := gets.Load(); n != 2 {
		t.Errorf("%d status checks, want 2", n)
	}
	if st, stock := v.state(t, r.OrderID), v.stock(t); st.status != "pending" || stock != 2 {
		t.Errorf("row %+v, stock %d; want still pending and 2", st, stock)
	}
}

func TestResetStopsBackgroundWork(t *testing.T) {
	var gets atomic.Int64
	v := startWrapped(t, withChecks(StatusCheck{FirstAfterMS: 300, IntervalMS: 100, MaxChecks: 3}), 3,
		pendingPay(100, 0), countGets(&gets))
	code, r, raw := v.buy(t, "k1", 1)
	if code != http.StatusAccepted || r.Outcome != "pending" {
		t.Fatalf("%d %s, want 202 pending", code, raw)
	}
	if n := v.outstanding(t); n != 1 {
		t.Fatalf("outstanding %d, want 1 check in progress", n)
	}
	postJSON(t, v.url+"/admin/reset", `{"seed":"00000000000000ff"}`)
	if n := v.outstanding(t); n != 0 {
		t.Errorf("outstanding %d right after reset, want 0", n)
	}
	time.Sleep(700 * time.Millisecond) // past every check the old run would have made
	if st := v.state(t, r.OrderID); st.status != "pending" {
		t.Errorf("row %+v, want still pending (no Confirm after reset)", st)
	}
	if n := gets.Load(); n != 0 {
		t.Errorf("%d status checks after reset, want 0", n)
	}
	if n := v.outstanding(t); n != 0 {
		t.Errorf("outstanding %d later, want 0", n)
	}
}

func TestPendingReplayIsIdempotent(t *testing.T) {
	cfg := testConfig()
	cfg.Checkout.Idempotency = true
	v := start(t, cfg, 3, pendingPay(3_600_000, 0))
	code1, r, raw1 := v.buy(t, "same", 1)
	code2, _, raw2 := v.buy(t, "same", 1)
	if code1 != http.StatusAccepted || r.Outcome != "pending" || code2 != code1 || raw2 != raw1 {
		t.Fatalf("first %d %q, second %d %q; want the same 202 pending twice", code1, raw1, code2, raw2)
	}
	if n := v.orders(t, "true"); n != 1 {
		t.Errorf("%d orders, want 1", n)
	}
}

// --- P6b: webhooks and delayed capture ---

const hookPath = "/webhooks/payments"

// hooksOn turns fakepay's webhooks on (delay 0), pointed at this checkout's /webhooks/payments.
func (v srv) hooksOn(t *testing.T, duplicateProb, lateAuthProb float64, lateAuthDelayMS uint64) {
	t.Helper()
	postJSON(t, v.payURL+"/admin/config", fmt.Sprintf(`{"webhooks":{"kind":"on","delay":{"kind":"constant","ns":0},
		"duplicate_prob":%v,"late_auth_prob":%v,"late_auth_delay":{"kind":"constant","ns":%d}},"webhook_url":%q}`,
		duplicateProb, lateAuthProb, lateAuthDelayMS*1_000_000, v.url+hookPath))
}

// hook posts one webhook body to the checkout and returns its status.
func (v srv) hook(t *testing.T, body string) int {
	t.Helper()
	resp, err := http.Post(v.url+hookPath, "application/json", strings.NewReader(body)) //nolint:noctx // test helper
	if err != nil {
		t.Error(err)
		return 0
	}
	_, _ = io.Copy(io.Discard, resp.Body)
	_ = resp.Body.Close()
	return resp.StatusCode
}

func event(typ, payID string, order uint64, status string) string {
	return fmt.Sprintf(`{"id":"evt_x","type":%q,"payment":{"id":%q,"order":%d,"buyer":1,"amount":100,"status":%q}}`,
		typ, payID, order, status)
}

type paySnapshot struct {
	Payments []struct {
		ID     string `json:"id"`
		Order  uint64 `json:"order"`
		Status string `json:"status"`
	} `json:"payments"`
	Scheduled int `json:"scheduled"`
	Webhooks  []struct {
		Type      string `json:"type"`
		Copies    int    `json:"copies"`
		Delivered bool   `json:"delivered"`
	} `json:"webhooks"`
}

func (v srv) paySnap(t *testing.T) paySnapshot {
	t.Helper()
	var s paySnapshot
	getJSON(t, http.MethodGet, v.payURL+"/admin/snapshot", &s)
	return s
}

// payStatus is fakepay's status of its only payment ("" when there is none).
func (v srv) payStatus(t *testing.T) string {
	t.Helper()
	if s := v.paySnap(t); len(s.Payments) == 1 {
		return s.Payments[0].Status
	}
	return ""
}

// recordRefunds wraps fakepay and records the status of every refund call.
func recordRefunds(mu *sync.Mutex, codes *[]int) func(http.Handler) http.Handler {
	return func(h http.Handler) http.Handler {
		return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			if !strings.HasSuffix(r.URL.Path, "/refund") {
				h.ServeHTTP(w, r)
				return
			}
			rec := httptest.NewRecorder()
			h.ServeHTTP(rec, r)
			mu.Lock()
			*codes = append(*codes, rec.Code)
			mu.Unlock()
			for k, vs := range rec.Header() {
				w.Header()[k] = vs
			}
			w.WriteHeader(rec.Code)
			_, _ = w.Write(rec.Body.Bytes())
		})
	}
}

func TestPendingConfirmsOnWebhook(t *testing.T) {
	v := start(t, testConfig(), 3, pendingPay(50, 0))
	v.hooksOn(t, 0, 0, 0)
	code, r, raw := v.buy(t, "k1", 1)
	if code != http.StatusAccepted || r.Outcome != "pending" {
		t.Fatalf("%d %s, want 202 pending", code, raw)
	}
	eventually(t, time.Second, "order confirmed", func() bool { return v.state(t, r.OrderID).status == "confirmed" })
	if st := v.state(t, r.OrderID); !strings.HasPrefix(st.paymentID, "pay_") {
		t.Errorf("row %+v, want the payment id", st)
	}
	if stock := v.stock(t); stock != 2 {
		t.Errorf("stock %d, want 2", stock)
	}
}

func TestDeclinedWebhookRestores(t *testing.T) {
	v := start(t, testConfig(), 3, pendingPay(50, 1))
	v.hooksOn(t, 0, 0, 0)
	code, r, raw := v.buy(t, "k1", 1)
	if code != http.StatusAccepted || r.Outcome != "pending" {
		t.Fatalf("%d %s, want 202 pending", code, raw)
	}
	eventually(t, time.Second, "order cancelled", func() bool { return v.state(t, r.OrderID).status == "cancelled" })
	if stock := v.stock(t); stock != 3 {
		t.Errorf("stock %d, want 3 (restored)", stock)
	}
}

func TestDuplicateAndLateWebhooksAreNoOps(t *testing.T) {
	v := start(t, testConfig(), 3, pendingPay(3_600_000, 0))
	code, r, raw := v.buy(t, "k1", 1)
	if code != http.StatusAccepted || r.Outcome != "pending" {
		t.Fatalf("%d %s, want 202 pending", code, raw)
	}
	if code := v.hook(t, event("payment.captured", "pay_1", r.OrderID, "captured")); code != http.StatusOK {
		t.Fatalf("first captured: %d, want 200", code)
	}
	first := v.state(t, r.OrderID)
	if first.status != "confirmed" || first.paymentID != "pay_1" {
		t.Fatalf("row %+v, want confirmed with pay_1", first)
	}
	for _, body := range []string{
		event("payment.captured", "pay_1", r.OrderID, "captured"),
		event("payment.declined", "pay_1", r.OrderID, "declined"),
	} {
		if code := v.hook(t, body); code != http.StatusOK {
			t.Errorf("%s: %d, want 200", body, code)
		}
	}
	if st := v.state(t, r.OrderID); st != first {
		t.Errorf("row %+v after the late webhooks, want unchanged %+v (confirmed once)", st, first)
	}
	if stock := v.stock(t); stock != 2 {
		t.Errorf("stock %d, want 2 (unchanged)", stock)
	}
}

func TestCaptureOnCancelledOrderRefundsOnce(t *testing.T) {
	var mu sync.Mutex
	var codes []int
	v := startWrapped(t, testConfig(), 3, payCfg(1, 1), recordRefunds(&mu, &codes))
	v.hooksOn(t, 1, 1, 200)
	code, r, raw := v.buy(t, "k1", 1)
	if code != http.StatusPaymentRequired || r.Outcome != "payment_failed" {
		t.Fatalf("%d %s, want 402 payment_failed", code, raw)
	}
	eventually(t, 2*time.Second, "fakepay payment refunded and every webhook delivered", func() bool {
		s := v.paySnap(t)
		done := s.Scheduled == 0 && len(s.Webhooks) == 3 // declined, captured (late auth), refunded
		for _, h := range s.Webhooks {
			done = done && h.Delivered
		}
		return done && v.payStatus(t) == "refunded"
	})
	mu.Lock()
	got := slices.Clone(codes)
	mu.Unlock()
	// Both copies refund under refund-order-<order>: the second is a replay of the first's 200.
	if !slices.Equal(got, []int{http.StatusOK, http.StatusOK}) {
		t.Fatalf("refund calls %v, want [200 200] (one per payment.captured copy)", got)
	}
	var d svc.Drained
	getJSON(t, http.MethodPost, v.payURL+"/admin/metrics/drain", &d)
	if d.Counters[`requests_total{box="pay",outcome="refunded"}`] != 1 || d.Counters[`requests_total{box="pay",outcome="replay"}`] != 1 {
		t.Errorf("fakepay counters %v, want one refund that moved money and one replay", d.Counters)
	}
	if st, stock := v.state(t, r.OrderID), v.stock(t); st.status != "cancelled" || stock != 3 {
		t.Errorf("row %+v, stock %d; want cancelled and 3", st, stock)
	}
}

func TestRefundOfUncapturedPaymentIsDone(t *testing.T) {
	var mu sync.Mutex
	var codes []int
	v := startWrapped(t, testConfig(), 3, payCfg(1, 1), recordRefunds(&mu, &codes))
	code, r, raw := v.buy(t, "k1", 1)
	if code != http.StatusPaymentRequired {
		t.Fatalf("%d %s, want 402", code, raw)
	}
	// A captured event for the cancelled order whose payment is in fact declined: the refund gets 400.
	if code := v.hook(t, event("payment.captured", "pay_1", r.OrderID, "captured")); code != http.StatusOK {
		t.Errorf("webhook %d, want 200 (payment_unexpected_state counts as done)", code)
	}
	mu.Lock()
	defer mu.Unlock()
	if len(codes) != 1 || codes[0] != http.StatusBadRequest {
		t.Errorf("refund calls %v, want one 400", codes)
	}
}

func TestWebhookUsesAThread(t *testing.T) {
	cfg := testConfig()
	cfg.Checkout.ThreadsPerReplica = 1
	cfg.Payment = &PaymentLink{BoxID: "pay", TimeoutMS: 10_000}
	entered, release, hookDone := make(chan struct{}), make(chan struct{}), make(chan struct{})
	releasePayment := sync.OnceFunc(func() { close(release) })
	v := startWrapped(t, cfg, 3, payCfg(1, 0), func(h http.Handler) http.Handler {
		return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			if r.Method == http.MethodPost && r.URL.Path == "/v1/payments" {
				close(entered)
				select {
				case <-release:
				case <-r.Context().Done():
					return
				}
			}
			h.ServeHTTP(w, r)
		})
	})
	wait, cancel := context.WithTimeout(t.Context(), 5*time.Second)
	defer cancel()
	var wg sync.WaitGroup
	defer func() {
		releasePayment()
		wg.Wait()
	}()
	wg.Go(func() {
		if code, _, raw := v.buy(t, "k1", 1); code != http.StatusOK {
			t.Errorf("buy: %d %s", code, raw)
		}
	})
	select {
	case <-entered: // checkout holds its only thread until this payment can finish
	case <-wait.Done():
		t.Fatal("checkout did not reach the payment provider")
	}
	wg.Go(func() {
		defer close(hookDone)
		if code := v.hook(t, event("payment.refunded", "pay_9", 9, "refunded")); code != http.StatusOK {
			t.Errorf("webhook: %d, want 200", code)
		}
	})
	for v.drain(t).Gauges[queueID] != 1 {
		select {
		case <-hookDone:
			t.Fatal("webhook completed while checkout still held the thread")
		default:
		}
		if !sleep(wait, 5*time.Millisecond) {
			t.Fatal("webhook did not appear in the checkout queue")
		}
	}
	releasePayment()
	wg.Wait()
	if depth := v.drain(t).Gauges[queueID]; depth != 0 {
		t.Errorf("%s = %v after the webhook finishes, want 0", queueID, depth)
	}
}

func delayedCapture(afterMS uint32) Config {
	cfg := testConfig()
	cfg.Payment = &PaymentLink{TimeoutMS: 1000, Capture: "delayed", CaptureAfterMS: afterMS}
	return cfg
}

func delayedPay(afterMS, autoVoidMS uint32) *fakepay.Config {
	p := payCfg(1, 0)
	p.Capture = fakepay.Capture{Kind: "delayed", AfterMs: afterMS, AutoVoidMs: autoVoidMS}
	return p
}

func TestDelayedCaptureConfirmsThenCaptures(t *testing.T) {
	v := start(t, delayedCapture(100), 3, delayedPay(100, 10_000))
	code, r, raw := v.buy(t, "k1", 1)
	if code != http.StatusOK || r.Outcome != "ok" {
		t.Fatalf("%d %s, want 200 ok", code, raw)
	}
	if st := v.state(t, r.OrderID); st.status != "confirmed" || st.paymentID != "pay_1" {
		t.Errorf("row %+v right after the reply, want confirmed with pay_1", st)
	}
	if st := v.payStatus(t); st != "authorized" {
		t.Errorf("fakepay status %q right after the reply, want authorized", st)
	}
	if n := v.outstanding(t); n != 1 {
		t.Errorf("outstanding %d right after the reply, want 1 (the capture)", n)
	}
	time.Sleep(300 * time.Millisecond)
	if st := v.payStatus(t); st != "captured" {
		t.Errorf("fakepay status %q after 300 ms, want captured", st)
	}
	if n := v.outstanding(t); n != 0 {
		t.Errorf("outstanding %d, want 0", n)
	}
}

func TestDelayedCaptureAutoVoided(t *testing.T) {
	v := start(t, delayedCapture(500), 3, delayedPay(500, 100))
	code, r, raw := v.buy(t, "k1", 1)
	if code != http.StatusOK || r.Outcome != "ok" {
		t.Fatalf("%d %s, want 200 ok", code, raw)
	}
	eventually(t, 2*time.Second, "capture attempted (outstanding 0)", func() bool { return v.outstanding(t) == 0 })
	if st := v.payStatus(t); st != "voided" {
		t.Errorf("fakepay status %q, want voided", st)
	}
	if st := v.state(t, r.OrderID); st.status != "confirmed" {
		t.Errorf("row %+v, want still confirmed (no capture behind it)", st)
	}
}

func TestWebhookBadBodyIs400(t *testing.T) {
	v := start(t, testConfig(), 3, payCfg(1, 0))
	for name, body := range map[string]string{
		"not json":       `{`,
		"no type":        `{"id":"evt_1","payment":{"id":"pay_1","order":1,"status":"captured"}}`,
		"no payment id":  `{"id":"evt_1","type":"payment.captured","payment":{"order":1,"status":"captured"}}`,
		"order 0":        `{"id":"evt_1","type":"payment.captured","payment":{"id":"pay_1","order":0,"status":"captured"}}`,
		"two values":     event("payment.captured", "pay_1", 1, "captured") + `{}`,
		"payment string": `{"id":"evt_1","type":"payment.captured","payment":"pay_1"}`,
	} {
		if code := v.hook(t, body); code != http.StatusBadRequest {
			t.Errorf("%s: %d, want 400", name, code)
		}
	}
}
