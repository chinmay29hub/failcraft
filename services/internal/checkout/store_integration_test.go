//go:build integration

package checkout

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"maps"
	"os"
	"slices"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"

	"github.com/chinmay29hub/failcraft/services/internal/testpg"
)

const sku = "sku-0"

var kinds = []string{"naive_rmw", "select_for_update", "optimistic", "conditional_update"}

// env is one Postgres container: super seeds and asserts, app backs the Store.
type env struct{ super, app *pgxpool.Pool }

func newEnv(t *testing.T, maxConnections int, appConns int32) env {
	t.Helper()
	superDSN, appDSN := testpg.Start(t, maxConnections)
	return env{super: newPool(t, superDSN, 2), app: newPool(t, appDSN, appConns)}
}

func newPool(t *testing.T, dsn string, maxConns int32) *pgxpool.Pool {
	t.Helper()
	cfg, err := pgxpool.ParseConfig(dsn)
	if err != nil {
		t.Fatal(err)
	}
	cfg.MaxConns = maxConns
	p, err := pgxpool.NewWithConfig(t.Context(), cfg)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(p.Close)
	return p
}

// hotRow is the concurrency setup: stock 50, a warmed pool of 32, AppTime 2 ms.
func hotRow(t *testing.T, limit *int32) env {
	t.Helper()
	e := newEnv(t, 40, 32)
	e.seed(t, sku, 50, limit)
	e.warm(t)
	return e
}

func (e env) exec(t *testing.T, sql string, args ...any) {
	t.Helper()
	if _, err := e.super.Exec(t.Context(), sql, args...); err != nil {
		t.Fatal(err)
	}
}

func (e env) num(t *testing.T, sql string, args ...any) int64 {
	t.Helper()
	var n int64
	if err := e.super.QueryRow(t.Context(), sql, args...).Scan(&n); err != nil {
		t.Fatal(err)
	}
	return n
}

// seed empties orders and leaves one SKU row.
func (e env) seed(t *testing.T, id string, stock int64, limit *int32) {
	t.Helper()
	e.exec(t, "TRUNCATE orders, skus RESTART IDENTITY")
	e.exec(t, "INSERT INTO skus (id, stock, stock_initial, per_user_limit) VALUES ($1, $2, $2, $3)", id, stock, limit)
}

func (e env) stock(t *testing.T) int64 {
	return e.num(t, "SELECT stock FROM skus WHERE id = $1", sku)
}

func (e env) live(t *testing.T) int64 {
	return e.num(t, "SELECT count(*) FROM orders WHERE status <> 'cancelled'")
}

type orderState struct{ status, confirmedAt, paymentID string } // "" for NULL

func (e env) state(t *testing.T, order uint64) orderState {
	t.Helper()
	var s orderState
	err := e.super.QueryRow(t.Context(), `SELECT status, coalesce(confirmed_at::text, ''), coalesce(payment_id, '')
		FROM orders WHERE id = $1`, order).Scan(&s.status, &s.confirmedAt, &s.paymentID)
	if err != nil {
		t.Fatal(err)
	}
	return s
}

// warm opens every app connection up front, so a burst starts its transactions together.
func (e env) warm(t *testing.T) {
	t.Helper()
	conns := make([]*pgxpool.Conn, e.app.Config().MaxConns)
	defer func() {
		for _, c := range conns {
			if c != nil {
				c.Release()
			}
		}
	}()
	for i := range conns {
		c, err := e.app.Acquire(t.Context())
		if err != nil {
			t.Fatal(err)
		}
		conns[i] = c
	}
}

func (e env) store(kind string, iso pgx.TxIsoLevel, limit string) *Store {
	return &Store{Pool: e.app, Strategy: Strategy{Kind: kind}, Iso: iso, Limit: limit,
		AppTime: func() time.Duration { return 2 * time.Millisecond }}
}

func attemptBy(buyer uint32) Attempt {
	return Attempt{Req: uint64(buyer), Attempt: 1, Buyer: buyer, SKU: sku, Qty: 1, Key: fmt.Sprintf("key-%d", buyer)}
}

func distinct(i uint32) uint32 { return i + 1 }
func sameBuyer(uint32) uint32  { return 1 }

// burst runs n Reserve calls (qty 1) at once and returns their results.
func burst(t *testing.T, s Stock, n uint32, buyer func(i uint32) uint32) []Result {
	out := make([]Result, n)
	gate := make(chan struct{})
	var wg sync.WaitGroup
	for i := range n {
		wg.Go(func() {
			<-gate
			a := attemptBy(buyer(i))
			a.Req, a.Key = uint64(i)+1, fmt.Sprintf("key-%d", i)
			out[i] = s.Reserve(t.Context(), a)
		})
	}
	close(gate)
	wg.Wait()
	return out
}

// tally counts results by outcome, or outcome/code when a code is set.
func tally(t *testing.T, rs []Result) map[string]int {
	t.Helper()
	m := map[string]int{}
	for _, r := range rs {
		k := r.Outcome
		if r.Code != "" {
			k += "/" + r.Code
		}
		m[k]++
	}
	t.Logf("results %v", m)
	return m
}

func allow(t *testing.T, got map[string]int, keys ...string) {
	t.Helper()
	for k, n := range got {
		if !slices.Contains(keys, k) {
			t.Errorf("unexpected result %s ×%d in %v", k, n, got)
		}
	}
}

func TestConformanceVectors(t *testing.T) {
	raw, err := os.ReadFile("../../../testdata/conformance/checkout.json")
	if err != nil {
		t.Fatal(err)
	}
	var v struct {
		Version int `json:"version"`
		Cases   []struct {
			Name              string          `json:"name"`
			Strategy          json.RawMessage `json:"strategy"`
			Isolation         string          `json:"isolation"`
			PerUserLimitCheck string          `json:"per_user_limit_check"`
			SKU               struct {
				ID           string `json:"id"`
				Stock        int64  `json:"stock"`
				PerUserLimit *int32 `json:"per_user_limit"`
			} `json:"sku"`
			Steps []struct {
				Op          string `json:"op"`
				Buyer       uint32 `json:"buyer"`
				Expect      string `json:"expect"`
				Stock       int64  `json:"stock"`
				OrderOfStep int    `json:"order_of_step"`
			} `json:"steps"`
		} `json:"cases"`
	}
	dec := json.NewDecoder(bytes.NewReader(raw))
	dec.DisallowUnknownFields()
	if err := dec.Decode(&v); err != nil || v.Version != 1 || len(v.Cases) == 0 {
		t.Fatalf("checkout.json: version %d, %d cases, %v", v.Version, len(v.Cases), err)
	}
	e := newEnv(t, 10, 4)
	for _, c := range v.Cases {
		t.Run(c.Name, func(t *testing.T) {
			strategy, err := ParseStrategy(c.Strategy)
			if err != nil {
				t.Fatal(err)
			}
			iso, err := ParseIsolation(c.Isolation)
			if err != nil {
				t.Fatal(err)
			}
			e.seed(t, c.SKU.ID, c.SKU.Stock, c.SKU.PerUserLimit)
			s := &Store{Pool: e.app, Strategy: strategy, Iso: iso, Limit: c.PerUserLimitCheck}
			orders := make([]uint64, len(c.Steps))
			var req uint64
			for i, st := range c.Steps {
				switch st.Op {
				case "reserve":
					req++
					r := s.Reserve(t.Context(), Attempt{Req: req, Attempt: 1, Buyer: st.Buyer, SKU: c.SKU.ID, Qty: 1,
						Key: fmt.Sprintf("key-%d", req)})
					if r.Outcome != st.Expect {
						t.Fatalf("step %d: reserve = %+v, want %s", i, r, st.Expect)
					}
					orders[i] = r.Order
				case "cancel":
					if st.OrderOfStep < 0 || st.OrderOfStep >= i || orders[st.OrderOfStep] == 0 {
						t.Fatalf("step %d: step %d made no order", i, st.OrderOfStep)
					}
					if err := s.Cancel(t.Context(), orders[st.OrderOfStep], "restore"); err != nil {
						t.Fatalf("step %d: %v", i, err)
					}
				default:
					t.Fatalf("step %d: unknown op %q", i, st.Op)
				}
				if got := e.num(t, "SELECT stock FROM skus WHERE id = $1", c.SKU.ID); got != st.Stock {
					t.Fatalf("step %d: stock %d, want %d", i, got, st.Stock)
				}
			}
		})
	}
}

func TestNaiveLosesUpdatesUnderConcurrency(t *testing.T) {
	e := hotRow(t, nil)
	got := tally(t, burst(t, e.store("naive_rmw", pgx.ReadCommitted, "none"), 200, distinct))
	allow(t, got, "ok", "sold_out")
	live, stock := e.live(t), e.stock(t)
	if int64(got["ok"]) != live {
		t.Errorf("%d ok results, %d live orders", got["ok"], live)
	}
	if live <= 50-stock {
		t.Errorf("%d orders and final stock %d: no lost update", live, stock)
	}
}

func TestConditionalNeverOversells(t *testing.T) {
	e := hotRow(t, nil)
	got := tally(t, burst(t, e.store("conditional_update", pgx.ReadCommitted, "none"), 200, distinct))
	if want := map[string]int{"ok": 50, "sold_out": 150}; !maps.Equal(got, want) {
		t.Errorf("results %v, want %v", got, want)
	}
	if live, stock := e.live(t), e.stock(t); live != 50 || stock != 0 {
		t.Errorf("%d orders and final stock %d, want 50 and 0", live, stock)
	}
}

func TestSelectForUpdateNeverOversells(t *testing.T) {
	e := hotRow(t, nil)
	got := tally(t, burst(t, e.store("select_for_update", pgx.ReadCommitted, "none"), 200, distinct))
	allow(t, got, "ok", "sold_out")
	if live, stock := e.live(t), e.stock(t); live != 50 || stock != 0 || got["ok"] != 50 {
		t.Errorf("%d orders, final stock %d, results %v; want 50 orders, stock 0", live, stock, got)
	}
}

func TestOptimisticConflictsNeverOversell(t *testing.T) {
	e := hotRow(t, nil)
	got := tally(t, burst(t, e.store("optimistic", pgx.ReadCommitted, "none"), 200, distinct))
	allow(t, got, "ok", "sold_out", "error/conflict")
	if got["error/conflict"] == 0 {
		t.Errorf("results %v, want some conflicts", got)
	}
	if live, stock := e.live(t), e.stock(t); live > 50 || live != 50-stock || int64(got["ok"]) != live {
		t.Errorf("%d orders, final stock %d, %d ok; want orders == ok == 50 - stock", live, stock, got["ok"])
	}
}

func TestRepeatableReadTurnsLostUpdatesInto40001(t *testing.T) {
	e := hotRow(t, nil)
	got := tally(t, burst(t, e.store("naive_rmw", pgx.RepeatableRead, "none"), 200, distinct))
	allow(t, got, "ok", "sold_out", "error/40001")
	if got["error/40001"] == 0 {
		t.Errorf("results %v, want some 40001", got)
	}
	if live, stock := e.live(t), e.stock(t); live != 50-stock || int64(got["ok"]) != live {
		t.Errorf("%d orders, final stock %d, %d ok; want orders == ok == 50 - stock", live, stock, got["ok"])
	}
}

func TestNaiveLimitCanBeExceeded(t *testing.T) {
	e := hotRow(t, new(int32(1)))
	got := tally(t, burst(t, e.store("conditional_update", pgx.ReadCommitted, "naive"), 20, sameBuyer))
	allow(t, got, "ok", "limit_exceeded")
	if n := e.num(t, "SELECT count(*) FROM orders WHERE buyer = 1 AND status <> 'cancelled'"); n <= 1 || n != int64(got["ok"]) {
		t.Errorf("buyer 1 has %d orders (results %v), want more than 1", n, got)
	}
}

func TestUniqueConstraintLimitHolds(t *testing.T) {
	e := hotRow(t, new(int32(1)))
	got := tally(t, burst(t, e.store("conditional_update", pgx.ReadCommitted, "unique_constraint"), 20, sameBuyer))
	if want := map[string]int{"ok": 1, "limit_exceeded/unique_violation": 19}; !maps.Equal(got, want) {
		t.Errorf("results %v, want %v", got, want)
	}
	if live, stock := e.live(t), e.stock(t); live != 1 || stock != 49 {
		t.Errorf("%d orders and stock %d, want 1 and 49 (violations roll back)", live, stock)
	}
}

func TestAppTimeOncePerTransaction(t *testing.T) {
	e := newEnv(t, 10, 4)
	for _, kind := range kinds {
		t.Run(kind, func(t *testing.T) {
			e.seed(t, sku, 10, nil)
			var calls atomic.Int32
			s := e.store(kind, pgx.ReadCommitted, "none")
			s.AppTime = func() time.Duration { calls.Add(1); return 0 }

			r := s.Reserve(t.Context(), attemptBy(1))
			if n := calls.Swap(0); r.Outcome != "ok" || n != 1 {
				t.Fatalf("reserve = %+v with %d AppTime calls, want ok with 1", r, n)
			}
			if err := s.Cancel(t.Context(), r.Order, "restore"); err != nil {
				t.Fatal(err)
			}
			want := int32(1)
			if kind == "conditional_update" {
				want = 0
			}
			if n := calls.Swap(0); n != want {
				t.Errorf("cancel: %d AppTime calls, want %d", n, want)
			}
			e.exec(t, "UPDATE skus SET stock = 0")
			if r := s.Reserve(t.Context(), attemptBy(2)); r.Outcome != "sold_out" || calls.Load() != 1 {
				t.Errorf("sold-out reserve = %+v with %d AppTime calls, want sold_out with 1", r, calls.Load())
			}
		})
	}
}

func TestReserveRecordsOrderRow(t *testing.T) {
	e := newEnv(t, 10, 4)
	for _, kind := range kinds {
		t.Run(kind, func(t *testing.T) {
			e.seed(t, sku, 10, new(int32(1)))
			r := e.store(kind, pgx.ReadCommitted, "unique_constraint").
				Reserve(t.Context(), Attempt{Req: 7, Attempt: 2, Buyer: 5, SKU: sku, Qty: 3, Key: "key-7"})
			if r.Outcome != "ok" {
				t.Fatalf("reserve = %+v", r)
			}
			var o struct {
				req, attempt, buyer, qty, wrote int64
				sku, key, status                string
				slot                            *int32
				read                            *int64
				readAt, wroteAt                 *time.Time
			}
			err := e.super.QueryRow(t.Context(), `SELECT req, attempt, buyer, qty, wrote_stock, sku, key, status, slot,
				read_stock, read_at, wrote_at FROM orders WHERE id = $1`, r.Order).
				Scan(&o.req, &o.attempt, &o.buyer, &o.qty, &o.wrote, &o.sku, &o.key, &o.status, &o.slot, &o.read, &o.readAt, &o.wroteAt)
			if err != nil {
				t.Fatal(err)
			}
			conditional := kind == "conditional_update"
			switch {
			case o.req != 7 || o.attempt != 2 || o.buyer != 5 || o.qty != 3 || o.sku != sku || o.key != "key-7" || o.status != "pending":
				t.Errorf("order %+v", o)
			case o.slot == nil || *o.slot != 1:
				t.Errorf("slot %v, want 1", o.slot)
			case o.wrote != 7 || o.wroteAt == nil:
				t.Errorf("wrote %d at %v, want 7 at a time", o.wrote, o.wroteAt)
			case conditional && (o.read != nil || o.readAt != nil):
				t.Errorf("read %v at %v, want NULL (no read)", o.read, o.readAt)
			case !conditional && (o.read == nil || *o.read != 10 || o.readAt == nil || o.readAt.After(*o.wroteAt)):
				t.Errorf("read %v at %v, write at %v; want 10, before the write", o.read, o.readAt, o.wroteAt)
			}
		})
	}
}

func TestDirectInsertsConfirmed(t *testing.T) {
	e := newEnv(t, 10, 4)
	e.seed(t, sku, 10, nil)
	direct := e.store("conditional_update", pgx.ReadCommitted, "none")
	direct.Direct = true
	r := direct.Reserve(t.Context(), attemptBy(1))
	before := e.state(t, r.Order)
	if r.Outcome != "ok" || before.status != "confirmed" || before.confirmedAt == "" || before.paymentID != "" {
		t.Fatalf("reserve = %+v, row %+v; want ok, confirmed, no payment", r, before)
	}
	if confirmed, err := direct.Confirm(t.Context(), r.Order, "pay_1"); err != nil || confirmed {
		t.Fatalf("Confirm = (%t, %v); want false, nil for a direct order", confirmed, err)
	}
	if after := e.state(t, r.Order); after != before {
		t.Errorf("Confirm changed a confirmed order: %+v -> %+v", before, after)
	}

	// Without Direct the order is pending until Confirm; Cancel is then a no-op.
	s := e.store("conditional_update", pgx.ReadCommitted, "none")
	r = s.Reserve(t.Context(), attemptBy(2))
	if st := e.state(t, r.Order); r.Outcome != "ok" || st.status != "pending" || st.confirmedAt != "" {
		t.Fatalf("reserve = %+v, row %+v; want ok, pending", r, st)
	}
	if confirmed, err := s.Confirm(t.Context(), r.Order, "pay_2"); err != nil || !confirmed {
		t.Fatalf("Confirm = (%t, %v); want true, nil for a pending order", confirmed, err)
	}
	if err := s.Cancel(t.Context(), r.Order, "restore"); err != nil {
		t.Fatal(err)
	}
	if st, stock := e.state(t, r.Order), e.stock(t); st.status != "confirmed" || st.paymentID != "pay_2" || st.confirmedAt == "" || stock != 8 {
		t.Errorf("row %+v, stock %d; want confirmed with pay_2, stock 8", st, stock)
	}
}

func TestConfirmReportsExpired(t *testing.T) {
	e := newEnv(t, 10, 4)
	e.seed(t, sku, 1, nil)
	s := e.store("conditional_update", pgx.ReadCommitted, "none")
	r := s.Reserve(t.Context(), attemptBy(1))
	if r.Outcome != "ok" {
		t.Fatalf("reserve = %+v; want ok", r)
	}
	if err := s.Cancel(t.Context(), r.Order, "expired"); err != nil {
		t.Fatal(err)
	}
	if confirmed, err := s.Confirm(t.Context(), r.Order, "late_capture"); err != nil || confirmed {
		t.Fatalf("Confirm = (%t, %v); want false, nil for an expired order", confirmed, err)
	}
}

func TestTooManyClients(t *testing.T) {
	e := newEnv(t, 10, 30)
	e.seed(t, sku, 50, nil)
	s := e.store("conditional_update", pgx.ReadCommitted, "none")
	s.AppTime = func() time.Duration { return 50 * time.Millisecond } // keep the opened connections busy
	got := tally(t, burst(t, s, 30, distinct))
	allow(t, got, "ok", "error/too_many_clients")
	if got["error/too_many_clients"] == 0 {
		t.Errorf("results %v, want some too_many_clients", got)
	}
}

func TestTimeoutCode(t *testing.T) {
	e := newEnv(t, 10, 4)
	e.seed(t, sku, 10, nil)
	holder, err := e.super.Begin(t.Context())
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = holder.Rollback(t.Context()) }()
	if _, err := holder.Exec(t.Context(), "SELECT stock FROM skus WHERE id = $1 FOR UPDATE", sku); err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(t.Context(), 50*time.Millisecond)
	defer cancel()
	if r := e.store("select_for_update", pgx.ReadCommitted, "none").Reserve(ctx, attemptBy(1)); r != (Result{Outcome: "error", Code: "timeout"}) {
		t.Fatalf("reserve = %+v, want error/timeout", r)
	}
	if err := holder.Rollback(t.Context()); err != nil {
		t.Fatal(err)
	}
	if stock, live := e.stock(t), e.live(t); stock != 10 || live != 0 {
		t.Errorf("stock %d, %d orders after the timeout; want 10 and 0", stock, live)
	}
}

func TestCancelRestoresStock(t *testing.T) {
	e := newEnv(t, 10, 4)
	reserve3 := func(t *testing.T, s *Store) uint64 {
		t.Helper()
		r := s.Reserve(t.Context(), Attempt{Req: 1, Attempt: 1, Buyer: 1, SKU: sku, Qty: 3, Key: "key-1"})
		if stock := e.stock(t); r.Outcome != "ok" || stock != 7 {
			t.Fatalf("reserve = %+v, stock %d; want ok, 7", r, stock)
		}
		return r.Order
	}
	for _, kind := range kinds {
		t.Run(kind, func(t *testing.T) {
			e.seed(t, sku, 10, nil)
			s := e.store(kind, pgx.ReadCommitted, "none")
			order := reserve3(t, s)
			for i := range 2 { // the second Cancel is a no-op
				if err := s.Cancel(t.Context(), order, "restore"); err != nil {
					t.Fatal(err)
				}
				if st, stock := e.state(t, order), e.stock(t); st.status != "cancelled" || stock != 10 {
					t.Fatalf("cancel %d: status %s, stock %d; want cancelled, 10", i+1, st.status, stock)
				}
			}
		})
	}
	t.Run("optimistic-conflict-rolls-back", func(t *testing.T) {
		e.seed(t, sku, 10, nil)
		s := e.store("optimistic", pgx.ReadCommitted, "none")
		order := reserve3(t, s)
		s.AppTime = func() time.Duration { e.exec(t, "UPDATE skus SET version = version + 1"); return 0 }
		if err := s.Cancel(t.Context(), order, "restore"); err == nil {
			t.Fatal("Cancel succeeded across a version change")
		}
		if st, stock := e.state(t, order), e.stock(t); st.status != "pending" || stock != 7 {
			t.Fatalf("after the conflict: status %s, stock %d; want pending, 7", st.status, stock)
		}
		s.AppTime = nil
		if err := s.Cancel(t.Context(), order, "restore"); err != nil {
			t.Fatal(err)
		}
		if st, stock := e.state(t, order), e.stock(t); st.status != "cancelled" || stock != 10 {
			t.Fatalf("retry: status %s, stock %d; want cancelled, 10", st.status, stock)
		}
	})
}
