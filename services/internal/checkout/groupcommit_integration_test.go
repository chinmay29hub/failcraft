//go:build integration

package checkout

import (
	"context"
	"encoding/json"
	"testing"
	"time"

	"github.com/chinmay29hub/failcraft/services/internal/svc"
)

func configuredStock(t *testing.T, e env, strategy, limit string, deps StockDeps) Stock {
	t.Helper()
	cfg := Config{
		Store:    StoreLink{BoxID: "pg", Strategy: json.RawMessage(strategy), Isolation: "read_committed"},
		Checkout: CheckoutBox{PerUserLimitCheck: limit},
		Payment:  &PaymentLink{}, // preserve pending orders for compensation assertions
	}
	deps.StoreBox = cfg.Store.BoxID
	s, err := NewStock(cfg, e.app, deps)
	if err != nil {
		t.Fatal(err)
	}
	return s
}

func TestGroupCommitBatchesAndNeverOversells(t *testing.T) {
	e := newEnv(t, 100, 4)
	e.seed(t, sku, 50, nil)
	e.warm(t)
	sizes := make(chan int64, 200)
	store := configuredStock(t, e, `{"kind":"group_commit","max_batch":32,"max_wait_us":2000}`, "none",
		StockDeps{Observe: func(id string, n int64) {
			if id != svc.MetricID("batch_size", "box", "pg") {
				t.Errorf("batch metric = %q", id)
			}
			sizes <- n
		}})
	got := tally(t, burst(t, store, 200, distinct))
	allow(t, got, "ok", "sold_out")
	if got["ok"] != 50 || got["sold_out"] != 150 || e.stock(t) != 0 || e.live(t) != 50 {
		t.Fatalf("got %v, stock %d, orders %d; want 50 ok, 150 sold_out, stock 0 and 50 orders", got, e.stock(t), e.live(t))
	}
	count := len(sizes)
	var total int64
	for range count {
		n := <-sizes
		if n < 1 || n > 32 {
			t.Errorf("batch size %d outside 1..32", n)
		}
		total += n
	}
	if total != 200 || count >= 200 {
		t.Fatalf("%d members in %d batches; want all 200 members, fewer than 200 batches", total, count)
	}
}

func TestGroupCommitJudgesUniqueViolatorsFirst(t *testing.T) {
	e := newEnv(t, 10, 4)
	e.seed(t, sku, 2, new(int32(1)))
	s := configuredStock(t, e, `{"kind":"group_commit","max_batch":4,"max_wait_us":1000}`, "unique_constraint", StockDeps{}).(*GroupCommit)
	got := runGroup(t, s, attemptBy(1), attemptBy(1), attemptBy(2), attemptBy(3))
	if got[0].Outcome != "ok" || got[1] != (Result{Outcome: "limit_exceeded", Code: "unique_violation"}) ||
		got[2].Outcome != "ok" || got[3] != (Result{Outcome: "sold_out"}) {
		t.Fatalf("results = %+v; want ok, unique_violation, ok, sold_out", got)
	}
	if n := e.num(t, `SELECT count(*) FROM orders WHERE read_stock = 2 AND wrote_stock = 0 AND read_at <= wrote_at`); n != 2 {
		t.Fatalf("orders with common before/after values = %d, want 2", n)
	}
	got = runGroup(t, s, attemptBy(2), attemptBy(3), attemptBy(3))
	if got[0].Code != "unique_violation" || got[1].Outcome != "sold_out" || got[2].Code != "unique_violation" {
		t.Fatalf("results with empty stock = %+v; want existing buyer rejected and the second of the duplicates rejected", got)
	}
}

func TestGroupCommitWindowCloses(t *testing.T) {
	e := newEnv(t, 10, 4)
	e.seed(t, sku, 1, nil)
	e.warm(t)
	s := configuredStock(t, e, `{"kind":"group_commit","max_batch":32,"max_wait_us":1000}`, "none", StockDeps{})
	ctx, cancel := context.WithTimeout(t.Context(), 50*time.Millisecond)
	defer cancel()
	if r := s.Reserve(ctx, attemptBy(1)); r.Outcome != "ok" {
		t.Fatalf("single member = %+v; want ok within 50 ms", r)
	}
}

func TestGroupCommitCancelledMemberLeavesNoOrder(t *testing.T) {
	e := newEnv(t, 10, 4)
	e.seed(t, sku, 2, nil)
	s := configuredStock(t, e, `{"kind":"group_commit","max_batch":2,"max_wait_us":60000000}`, "none", StockDeps{})
	ctx, cancel := context.WithTimeout(t.Context(), 20*time.Millisecond)
	defer cancel()
	if got := s.Reserve(ctx, attemptBy(1)); got != (Result{Outcome: "error", Code: "timeout"}) {
		t.Fatalf("cancelled member = %+v; want timeout", got)
	}
	if e.stock(t) != 2 || e.live(t) != 0 {
		t.Fatal("cancelled queued member wrote stock or an order")
	}
}

func TestGroupCommitCancelsInFlightBatch(t *testing.T) {
	e := newEnv(t, 10, 4)
	e.seed(t, sku, 2, nil)
	ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
	defer cancel()
	holder, err := e.super.Begin(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = holder.Rollback(t.Context()) }()
	if _, err := holder.Exec(ctx, "SELECT stock FROM skus WHERE id = $1 FOR UPDATE", sku); err != nil {
		t.Fatal(err)
	}

	started := make(chan struct{}, 1)
	s := configuredStock(t, e, `{"kind":"group_commit","max_batch":2,"max_wait_us":60000000}`, "none", StockDeps{
		OnAcquire: func(time.Duration) { started <- struct{}{} },
	})
	memberCtx, cancelMember := context.WithCancel(ctx)
	defer cancelMember()
	results := make(chan Result, 2)
	go func() { results <- s.Reserve(memberCtx, attemptBy(1)) }()
	go func() { results <- s.Reserve(ctx, attemptBy(2)) }()
	select {
	case <-started:
	case <-ctx.Done():
		t.Fatal("batch did not close early at max_batch")
	}
	cancelMember()
	for range 2 {
		select {
		case r := <-results:
			if r != (Result{Outcome: "error", Code: "timeout"}) {
				t.Fatalf("aborted member = %+v; want retryable timeout", r)
			}
		case <-ctx.Done():
			t.Fatal("batch did not finish when a member cancelled")
		}
	}
	if err := holder.Rollback(ctx); err != nil {
		t.Fatal(err)
	}
	if e.stock(t) != 2 || e.live(t) != 0 {
		t.Fatal("cancelled transaction wrote stock or orders")
	}
	if got := runGroup(t, s.(*GroupCommit), attemptBy(2))[0]; got.Outcome != "ok" {
		t.Fatalf("retry = %+v; want ok", got)
	}
}

func TestGroupCommitInsertFailureRollsBack(t *testing.T) {
	e := newEnv(t, 10, 4)
	e.seed(t, sku, 2, nil)
	s := configuredStock(t, e, `{"kind":"group_commit","max_batch":2,"max_wait_us":0}`, "none", StockDeps{}).(*GroupCommit)
	invalid := attemptBy(2)
	invalid.Qty = 0 // violates the orders check after the shared stock decrement
	for _, r := range runGroup(t, s, attemptBy(1), invalid) {
		if r != (Result{Outcome: "error", Code: "internal"}) {
			t.Fatalf("batch member = %+v; want the shared insert error", r)
		}
	}
	if e.stock(t) != 2 || e.live(t) != 0 {
		t.Fatal("failed batch committed stock or orders")
	}
	if r := s.Reserve(t.Context(), attemptBy(1)); r.Outcome != "ok" {
		t.Fatalf("retry = %+v; want ok", r)
	} else if err := s.Cancel(t.Context(), r.Order, "payment_failed"); err != nil || e.stock(t) != 2 {
		t.Fatalf("cancel error %v, remaining stock %d; want nil and 2", err, e.stock(t))
	}
}

// runGroup calls the writer on a fixed batch to assert each member's position and result.
func runGroup(t *testing.T, s *GroupCommit, attempts ...Attempt) []Result {
	t.Helper()
	batch := make([]*batchMember, len(attempts))
	for i, a := range attempts {
		batch[i] = &batchMember{ctx: t.Context(), a: a, result: make(chan Result, 1)}
	}
	s.commit(sku, batch)
	results := make([]Result, len(batch))
	for i, m := range batch {
		results[i] = <-m.result
	}
	return results
}
