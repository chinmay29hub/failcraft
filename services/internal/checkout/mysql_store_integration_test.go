//go:build integration

package checkout

import (
	"context"
	"database/sql"
	"fmt"
	"sync"
	"testing"
	"time"

	"github.com/chinmay29hub/failcraft/services/internal/testmysql"
)

// TestMySQLStore shares one container: a MySQL boots in seconds, a test per container would take minutes.
func TestMySQLStore(t *testing.T) {
	root, dsn := testmysql.Start(t, 40)
	conf, err := MySQLDSN(dsn)
	if err != nil {
		t.Fatal(err)
	}
	app, err := sql.Open("mysql", conf)
	if err != nil {
		t.Fatal(err)
	}
	app.SetMaxOpenConns(32)
	t.Cleanup(func() { _ = app.Close() })
	seed := func(stock int64) {
		t.Helper()
		for _, q := range []string{"DELETE FROM orders", "DELETE FROM skus", fmt.Sprintf("INSERT INTO skus (id, stock, stock_initial) VALUES ('%s', %d, %d)", sku, stock, stock)} {
			if _, err := root.Exec(q); err != nil {
				t.Fatal(err)
			}
		}
	}
	num := func(q string) (n int64) {
		t.Helper()
		if err := root.QueryRow(q).Scan(&n); err != nil {
			t.Fatal(err)
		}
		return n
	}
	store := func(kind string, iso sql.IsolationLevel) *MySQLStore {
		return NewMySQLStore(app, Strategy{Kind: kind}, iso, "none", false, func() time.Duration { return 2 * time.Millisecond }, nil)
	}

	t.Run("TestMySQLNaiveRRLosesUpdatesSilently", func(t *testing.T) {
		seed(1)
		s := store("naive_rmw", sql.LevelRepeatableRead)
		var arrived sync.WaitGroup // both transactions have read before either writes
		arrived.Add(2)
		s.waitAppTime = func(context.Context) error { arrived.Done(); arrived.Wait(); return nil }
		results := make([]Result, 2)
		var wg sync.WaitGroup
		for i := range results {
			wg.Go(func() { results[i] = s.Reserve(t.Context(), attemptBy(uint32(i)+1)) })
		}
		wg.Wait()
		for i, r := range results {
			if r.Outcome != "ok" || r.Code != "" {
				t.Errorf("attempt %d = %+v, want ok with no code (the lost update is silent on MySQL)", i, r)
			}
		}
		if got := num("SELECT stock FROM skus"); got != 0 {
			t.Errorf("stock = %d, want 0", got)
		}
		if got := num("SELECT count(*) FROM orders"); got != 2 {
			t.Errorf("orders = %d, want 2 (one unit, sold twice)", got)
		}
	})

	t.Run("TestMySQLConditionalUpdateNeverOversells", func(t *testing.T) {
		seed(10)
		s := store("conditional_update", sql.LevelRepeatableRead)
		results := make([]Result, 50)
		gate := make(chan struct{})
		var wg sync.WaitGroup
		for i := range results {
			wg.Go(func() { <-gate; results[i] = s.Reserve(t.Context(), attemptBy(uint32(i)+1)) })
		}
		close(gate)
		wg.Wait()
		counts := map[string]int{}
		for _, r := range results {
			counts[r.Outcome+"/"+r.Code]++
		}
		if counts["ok/"] != 10 || counts["sold_out/"] != 40 {
			t.Fatalf("results = %v, want 10 ok and 40 sold_out", counts)
		}
		if got := num("SELECT stock FROM skus"); got != 0 {
			t.Errorf("stock = %d, want 0", got)
		}
	})

	t.Run("TestMySQLDeadlockMapsToCode", func(t *testing.T) {
		seed(1)
		a, b := mustTx(t, app), mustTx(t, app)
		for _, tx := range []*sql.Tx{a, b} { // gap locks do not conflict with each other
			if _, err := tx.Exec("SELECT id FROM skus WHERE id = 'gap' FOR UPDATE"); err != nil {
				t.Fatal(err)
			}
		}
		errs := make(chan error, 2)
		go func() {
			_, err := a.Exec("INSERT INTO skus (id, stock, stock_initial) VALUES ('gap', 1, 1)")
			errs <- err
		}()
		time.Sleep(300 * time.Millisecond) // a now waits on b's gap lock
		_, errB := b.Exec("INSERT INTO skus (id, stock, stock_initial) VALUES ('gap', 1, 1)")
		_ = b.Rollback()
		errA := <-errs
		_ = a.Rollback()
		var codes []string
		for _, err := range []error{errA, errB} {
			if err != nil {
				codes = append(codes, codeOf(err))
			}
		}
		if len(codes) != 1 || codes[0] != "deadlock" {
			t.Fatalf("codes = %v (errors %v, %v), want exactly one deadlock", codes, errA, errB)
		}
	})

	t.Run("TestMySQLStrategiesRun", func(t *testing.T) {
		for _, kind := range []string{"naive_rmw", "select_for_update", "optimistic", "conditional_update"} {
			seed(5)
			r := store(kind, sql.LevelReadCommitted).Reserve(t.Context(), attemptBy(1))
			if r.Outcome != "ok" || r.Order == 0 {
				t.Errorf("%s: %+v, want ok with an order id", kind, r)
			}
			if got := num("SELECT stock FROM skus"); got != 4 {
				t.Errorf("%s: stock = %d, want 4", kind, got)
			}
		}
	})

	t.Run("TestMySQLCancelRestoresAndConfirms", func(t *testing.T) {
		seed(3)
		s := store("conditional_update", sql.LevelReadCommitted)
		r := s.Reserve(t.Context(), attemptBy(1))
		if err := s.Cancel(t.Context(), r.Order, "payment_failed"); err != nil {
			t.Fatal(err)
		}
		if got := num("SELECT stock FROM skus"); got != 3 {
			t.Errorf("stock after cancel = %d, want 3", got)
		}
		if ok, err := s.Confirm(t.Context(), r.Order, "pay-1"); ok || err != nil {
			t.Errorf("confirming a cancelled order = %v, %v; want false, nil", ok, err)
		}
		side := mySide{app}
		if own, err := side.claim(t.Context(), "k1"); !own || err != nil {
			t.Errorf("first claim = %v, %v", own, err)
		}
		if own, _ := side.claim(t.Context(), "k1"); own {
			t.Error("second claim owned the key")
		}
		if err := side.done(t.Context(), "k1", 200, []byte(`{"outcome":"ok"}`)); err != nil {
			t.Fatal(err)
		}
		if st, code, body, err := side.peek(t.Context(), "k1"); err != nil || st != "done" || code != 200 || len(body) == 0 {
			t.Errorf("peek = %q %d %s %v", st, code, body, err)
		}
	})
}

func mustTx(t *testing.T, db *sql.DB) *sql.Tx {
	t.Helper()
	tx, err := db.BeginTx(t.Context(), &sql.TxOptions{Isolation: sql.LevelRepeatableRead})
	if err != nil {
		t.Fatal(err)
	}
	return tx
}
