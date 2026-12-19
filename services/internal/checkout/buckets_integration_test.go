//go:build integration

package checkout

import (
	"context"
	"testing"
)

func TestBucketedSplitsAndFalseSoldOut(t *testing.T) {
	e := newEnv(t, 10, 4)
	e.seed(t, sku, 10, nil)
	e.exec(t, `INSERT INTO stock_buckets (sku, bucket, stock) VALUES
		($1, 0, 3), ($1, 1, 3), ($1, 2, 2), ($1, 3, 2)`, sku)
	e.exec(t, "UPDATE stock_buckets SET stock = 0 WHERE sku = $1 AND bucket = 0", sku)
	calls := 0
	deps := StockDeps{Rand: func() uint64 { return 0 }, AppTime: func(context.Context) error { calls++; return nil }}
	s := configuredStock(t, e, `{"kind":"bucketed","buckets":4,"probes":1}`, "none", deps)
	if r := s.Reserve(t.Context(), attemptBy(1)); r.Outcome != "sold_out" {
		t.Fatalf("one probe = %+v; want sold_out", r)
	}
	if n := e.num(t, "SELECT sum(stock) FROM stock_buckets WHERE sku = $1", sku); n != 7 {
		t.Fatalf("total remaining = %d, want 7", n)
	}
	s = configuredStock(t, e, `{"kind":"bucketed","buckets":4,"probes":2}`, "none", deps)
	r := s.Reserve(t.Context(), attemptBy(2))
	if r.Outcome != "ok" || e.num(t, "SELECT bucket FROM orders WHERE id = $1", r.Order) != 1 || calls != 2 {
		t.Fatalf("two probes = %+v, app time calls %d; want ok from bucket 1 and one draw per purchase", r, calls)
	}
	for range 2 {
		if err := s.Cancel(t.Context(), r.Order, "payment_failed"); err != nil {
			t.Fatal(err)
		}
	}
	if n := e.num(t, "SELECT stock FROM stock_buckets WHERE sku = $1 AND bucket = 1", sku); n != 3 || e.stock(t) != 10 {
		t.Fatalf("restored bucket stock %d, SKU stock %d; want 3 and 10", n, e.stock(t))
	}
	if n := e.num(t, "SELECT count(*) FROM orders WHERE id = $1 AND status = 'cancelled' AND cancel_reason = 'payment_failed'", r.Order); n != 1 {
		t.Fatal("cancelled order did not record payment_failed")
	}
}

func TestBucketedMissingBucketRollsBackCancel(t *testing.T) {
	e := newEnv(t, 10, 4)
	e.seed(t, sku, 1, nil)
	e.exec(t, "INSERT INTO stock_buckets (sku, bucket, stock) VALUES ($1, 0, 1)", sku)
	s := configuredStock(t, e, `{"kind":"bucketed","buckets":1,"probes":1}`, "none", StockDeps{Rand: func() uint64 { return 0 }})
	r := s.Reserve(t.Context(), attemptBy(1))
	if r.Outcome != "ok" {
		t.Fatalf("reserve = %+v; want ok", r)
	}
	e.exec(t, "DELETE FROM stock_buckets WHERE sku = $1 AND bucket = 0", sku)
	err := s.Cancel(t.Context(), r.Order, "payment_failed")
	if err == nil || e.state(t, r.Order).status != "pending" {
		t.Fatalf("cancel error %v, order status %s; want error and still pending", err, e.state(t, r.Order).status)
	}
}
