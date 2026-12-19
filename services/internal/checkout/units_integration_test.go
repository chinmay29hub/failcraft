//go:build integration

package checkout

import (
	"context"
	"encoding/json"
	"fmt"
	"net/http"
	"sync"
	"sync/atomic"
	"testing"
	"time"
)

func TestUnitsClaimLowestFreeWithoutWaiting(t *testing.T) {
	e := newEnv(t, 10, 4)
	e.seed(t, sku, 3, nil)
	seedUnits(t, e, 3)
	e.warm(t)
	hold, err := e.super.Begin(t.Context())
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = hold.Rollback(t.Context()) }()
	if _, err := hold.Exec(t.Context(), "SELECT id FROM units WHERE sku = $1 AND id = 0 FOR UPDATE", sku); err != nil {
		t.Fatal(err)
	}
	s := unitStock(t, e, "sold_out", StockDeps{})
	ctx, cancel := context.WithTimeout(t.Context(), 50*time.Millisecond)
	defer cancel()
	r := s.Reserve(ctx, attemptBy(1))
	if r.Outcome != "ok" || e.num(t, "SELECT unit FROM orders WHERE id = $1", r.Order) != 1 {
		t.Fatalf("reservation = %+v; want unit 1 without waiting for unit 0", r)
	}
	if confirmed, err := s.Confirm(t.Context(), r.Order, "pay_1"); err != nil || !confirmed {
		t.Fatalf("Confirm = (%t, %v); want true, nil", confirmed, err)
	}
	if n := e.num(t, "SELECT count(*) FROM units WHERE sku = $1 AND id = 1 AND status = 'sold' AND order_id = $2", sku, r.Order); n != 1 {
		t.Fatal("confirm did not mark the reserved unit sold")
	}
}

func TestUnitsOnEmptySoldOutVsWaitLocked(t *testing.T) {
	e := newEnv(t, 10, 4)
	e.seed(t, sku, 1, nil)
	seedUnits(t, e, 1)
	e.warm(t)
	ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
	defer cancel()
	hold, err := e.super.Begin(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = hold.Rollback(t.Context()) }()
	if _, err := hold.Exec(ctx, "SELECT id FROM units WHERE sku = $1 FOR UPDATE", sku); err != nil {
		t.Fatal(err)
	}
	if r := unitStock(t, e, "sold_out", StockDeps{}).Reserve(ctx, attemptBy(1)); r.Outcome != "sold_out" {
		t.Fatalf("sold_out with a locked unit = %+v", r)
	}
	acquired := make(chan struct{}, 1)
	s := unitStock(t, e, "wait_locked", StockDeps{OnAcquire: func(time.Duration) { acquired <- struct{}{} }})
	result := make(chan Result, 1)
	go func() { result <- s.Reserve(ctx, attemptBy(2)) }()
	select {
	case <-acquired:
	case <-ctx.Done():
		t.Fatal("wait_locked did not start its transaction")
	}
	select {
	case r := <-result:
		t.Fatalf("wait_locked returned before the holder released its lock: %+v", r)
	case <-time.After(20 * time.Millisecond):
	}
	if err := hold.Rollback(ctx); err != nil {
		t.Fatal(err)
	}
	select {
	case r := <-result:
		if r.Outcome != "ok" || e.num(t, "SELECT unit FROM orders WHERE id = $1", r.Order) != 0 {
			t.Fatalf("after releasing the lock = %+v; want unit 0", r)
		}
	case <-ctx.Done():
		t.Fatal("wait_locked did not finish after the lock was released")
	}
}

func TestUnitsNeverOversellUnderLoad(t *testing.T) {
	e := newEnv(t, 100, 32)
	e.seed(t, sku, 100, nil)
	seedUnits(t, e, 100)
	e.warm(t)
	got := tally(t, burst(t, unitStock(t, e, "wait_locked", StockDeps{}), 400, distinct))
	allow(t, got, "ok", "sold_out")
	if n := e.num(t, "SELECT count(*) FROM units WHERE status <> 'free'"); got["ok"] != 100 || got["sold_out"] != 300 || n != 100 || e.live(t) != 100 {
		t.Fatalf("results %v, assigned units %d, live orders %d; want 100 reservations", got, n, e.live(t))
	}
}

func TestExpiryStampAndTimeoutLeavesPending(t *testing.T) {
	cfg := unitsConfig()
	cfg.Orders = &OrderLink{BoxID: "pg", Expiry: true}
	cfg.Payment = &PaymentLink{BoxID: "pay", TimeoutMS: 100}
	cfg.Checkout.PaymentRetry = &RetryPolicy{MaxAttempts: 2, Backoff: Backoff{Kind: "none"}}
	var attempts atomic.Uint32
	v := startWrapped(t, cfg, 1, payCfg(1, 0), func(h http.Handler) http.Handler {
		return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			if r.Method == http.MethodPost && r.URL.Path == "/v1/payments" {
				attempts.Add(1)
				_ = sleep(r.Context(), 3*time.Second) // both responses exceed checkout's timeout
				return
			}
			h.ServeHTTP(w, r)
		})
	})
	seedUnits(t, v.env, 1)
	postJSON(t, v.url+"/admin/reset", `{"seed":"0000000000000001","payment_window_ms":60000}`)
	code, r, body := v.buy(t, "expiry-timeout", 1)
	if code != http.StatusAccepted || r.Outcome != "pending" || r.OrderID == 0 || attempts.Load() != 2 {
		t.Fatalf("reply %d %s with %d provider attempts; want 202 pending after both attempts", code, body, attempts.Load())
	}
	if n := v.num(t, `SELECT count(*) FROM orders JOIN units ON units.order_id = orders.id WHERE orders.id = $1
		AND orders.status = 'pending' AND units.status = 'reserved'
		AND extract(epoch FROM expires_at - created_at) BETWEEN 59 AND 61`, r.OrderID); n != 1 {
		t.Fatal("the unknown payment must keep the stamped pending order and its reserved unit")
	}
}

func TestConfirmAfterExpiryRefunds(t *testing.T) {
	for _, tc := range []struct {
		name, outcome, orderStatus, unitStatus, payStatus string
		code                                              int
	}{
		{"cancelled before capture", "payment_failed", "cancelled", "free", "refunded", http.StatusPaymentRequired},
		{"confirmed before capture reply", "ok", "confirmed", "sold", "captured", http.StatusOK},
	} {
		t.Run(tc.name, func(t *testing.T) {
			cfg := unitsConfig()
			cfg.Orders = &OrderLink{BoxID: "pg", Expiry: true}
			cfg.Payment = &PaymentLink{BoxID: "pay", TimeoutMS: 10_000}
			entered, release, done := make(chan struct{}), make(chan struct{}), make(chan struct{})
			releasePayment := sync.OnceFunc(func() { close(release) })
			v := startWrapped(t, cfg, 1, payCfg(1, 0), func(h http.Handler) http.Handler {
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
			seedUnits(t, v.env, 1)
			ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
			defer cancel()
			var code int
			var r reply
			var body string
			go func() {
				defer close(done)
				code, r, body = v.buy(t, "expiry-capture", 1)
			}()
			defer func() {
				releasePayment()
				<-done
			}()
			select {
			case <-entered:
			case <-ctx.Done():
				t.Fatal("checkout did not reach the payment barrier")
			}
			var order uint64
			if err := v.app.QueryRow(ctx, "SELECT id FROM orders WHERE status = 'pending'").Scan(&order); err != nil {
				t.Fatal(err)
			}
			if tc.orderStatus == "cancelled" {
				s, err := NewStock(cfg, v.app, StockDeps{})
				if err != nil {
					t.Fatal(err)
				}
				if err := s.Cancel(ctx, order, "expired"); err != nil {
					t.Fatal(err)
				}
			} else if code := v.hook(t, event("payment.captured", "pay_1", order, "captured")); code != http.StatusOK {
				t.Fatalf("prior confirm webhook = %d; want 200", code)
			}
			releasePayment()
			select {
			case <-done:
			case <-ctx.Done():
				t.Fatal("checkout did not finish after the payment was released")
			}
			if code != tc.code || r.Outcome != tc.outcome || r.OrderID != order {
				t.Fatalf("reply %d %s; want %d %s for order %d", code, body, tc.code, tc.outcome, order)
			}
			if status := v.payStatus(t); status != tc.payStatus {
				t.Fatalf("payment status = %q; want %q", status, tc.payStatus)
			}
			var orderStatus, refund, unitStatus string
			err := v.app.QueryRow(ctx, `SELECT orders.status, coalesce(refund_id, ''), units.status
				FROM orders JOIN units ON units.sku = orders.sku AND units.id = orders.unit WHERE orders.id = $1`, order).
				Scan(&orderStatus, &refund, &unitStatus)
			if err != nil {
				t.Fatal(err)
			}
			wantRefund := ""
			if tc.orderStatus == "cancelled" {
				wantRefund = "pay_1"
			}
			if orderStatus != tc.orderStatus || unitStatus != tc.unitStatus || refund != wantRefund {
				t.Fatalf("order %s, unit %s, refund %q; want %s, %s and %q", orderStatus, unitStatus, refund, tc.orderStatus, tc.unitStatus, wantRefund)
			}
		})
	}
}

func TestLegacyNoExpiryWorksWithoutAsyncColumns(t *testing.T) {
	cfg := testConfig()
	cfg.Store.Strategy = json.RawMessage(`{"kind":"conditional_update"}`)
	v := start(t, cfg, 1, payCfg(1, 1))
	v.exec(t, "ALTER TABLE orders DROP COLUMN expires_at, DROP COLUMN cancel_reason, DROP COLUMN refund_id")
	postJSON(t, v.url+"/admin/reset", `{"seed":"0000000000000001","payment_window_ms":60000}`)
	if code, r, raw := v.buy(t, "legacy-no-expiry", 1); code != http.StatusPaymentRequired || r.Outcome != "payment_failed" || v.stock(t) != 1 {
		t.Fatalf("legacy reply %d %s, stock %d; want 402 payment_failed with stock restored", code, raw, v.stock(t))
	}
}

func TestExpiryStampsSQLLayouts(t *testing.T) {
	e := newEnv(t, 10, 4)
	for _, strategy := range []string{
		`{"kind":"conditional_update"}`,
		`{"kind":"group_commit","max_batch":1,"max_wait_us":0}`,
		`{"kind":"bucketed","buckets":1,"probes":1}`,
		`{"kind":"row_per_unit","on_empty":"sold_out"}`,
	} {
		t.Run(strategy, func(t *testing.T) {
			e.seed(t, sku, 2, nil)
			e.exec(t, "TRUNCATE stock_buckets, units")
			e.exec(t, "INSERT INTO stock_buckets (sku, bucket, stock) VALUES ($1, 0, 2)", sku)
			seedUnits(t, e, 2)
			cfg := testConfig()
			cfg.Store.Strategy = json.RawMessage(strategy)
			cfg.Orders = &OrderLink{BoxID: "pg", Expiry: true}
			window := uint64(60000)
			s, err := NewStock(cfg, e.app, StockDeps{PaymentWindowMS: func() uint64 { return window }, Rand: func() uint64 { return 0 }})
			if err != nil {
				t.Fatal(err)
			}
			if r := s.Reserve(t.Context(), attemptBy(1)); r.Outcome != "ok" || e.num(t, `SELECT count(*) FROM orders WHERE id = $1
				AND status = 'confirmed' AND extract(epoch FROM expires_at - created_at) BETWEEN 59 AND 61`, r.Order) != 1 {
				t.Fatalf("reservation = %+v; want a direct sale with a 60-second expiry", r)
			}
			window = ^uint64(0)
			if r := s.Reserve(t.Context(), attemptBy(2)); r.Outcome != "ok" || e.num(t,
				"SELECT count(*) FROM orders WHERE id = $1 AND status = 'confirmed' AND expires_at = 'infinity'", r.Order) != 1 {
				t.Fatalf("reservation = %+v; want a direct sale with a saturated expiry", r)
			}
		})
	}
}

func unitStock(t *testing.T, e env, onEmpty string, deps StockDeps) Stock {
	t.Helper()
	return configuredStock(t, e, fmt.Sprintf(`{"kind":"row_per_unit","on_empty":%q}`, onEmpty), "none", deps)
}

func seedUnits(t *testing.T, e env, count int) {
	t.Helper()
	e.exec(t, "INSERT INTO units (sku, id, status) SELECT $1, id, 'free' FROM generate_series(0, $2 - 1) AS id", sku, count)
}

func unitsConfig() Config {
	cfg := testConfig()
	cfg.Store.Strategy = json.RawMessage(`{"kind":"row_per_unit","on_empty":"sold_out"}`)
	return cfg
}
