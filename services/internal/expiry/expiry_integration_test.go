//go:build integration

package expiry

import (
	"encoding/json"
	"fmt"
	"testing"
	"time"

	"github.com/jackc/pgx/v5"

	"github.com/chinmay29hub/failcraft/services/internal/testinfra"
	"github.com/chinmay29hub/failcraft/services/internal/testpg"
)

func TestSqlExpiry(t *testing.T) {
	e := expiryFixture(t, false, 1)
	seedHold(t, e, 1, -time.Minute, true)
	seedHold(t, e, 2, -time.Minute, true)
	seedHold(t, e, 3, time.Hour, true)
	ctx := t.Context()
	for round := range 3 {
		if err := e.tick(ctx); err != nil {
			t.Fatal(err)
		}
		if got := e.metrics.Drain().Counters[e.expired]; (round < 2 && got != 1) || (round == 2 && got != 0) {
			t.Fatalf("tick %d expired %d", round, got)
		}
	}
	for i := range uint64(3) {
		status, unit := holdState(t, e, i+1)
		if i < 2 && (status != "cancelled" || unit != "free") {
			t.Fatalf("due order %d = %s, %s", i+1, status, unit)
		}
		if i == 2 && (status != "pending" || unit != "reserved") {
			t.Fatalf("future order %d = %s, %s", i+1, status, unit)
		}
	}
	for i := uint64(4); i < 204; i++ {
		id, _ := seedHold(t, e, i, -time.Minute, true)
		confirm := make(chan error, 1)
		go func() {
			confirm <- pgx.BeginFunc(ctx, e.db, func(tx pgx.Tx) error {
				tag, err := tx.Exec(ctx, "UPDATE orders SET status='confirmed' WHERE id=$1 AND status='pending'", id)
				if err != nil || tag.RowsAffected() == 0 {
					return err
				}
				_, err = tx.Exec(ctx, "UPDATE units SET status='sold' WHERE order_id=$1", id)
				return err
			})
		}()
		if err := e.tick(ctx); err != nil {
			t.Fatal(err)
		}
		if err := <-confirm; err != nil {
			t.Fatal(err)
		}
		status, unit := holdState(t, e, id)
		consistent := (status == "confirmed" && unit == "sold") || (status == "cancelled" && unit == "free")
		if !consistent {
			t.Fatalf("order %d ended as %s with unit %s", id, status, unit)
		}
	}
}

func TestExpiryRestoresKVOnce(t *testing.T) {
	e := expiryFixture(t, true, 10)
	first, created := seedHold(t, e, 1, -time.Minute, false)
	seedHold(t, e, 2, -time.Minute, false)
	ctx := t.Context()
	if err := e.kv.Release(ctx, "sku", 8); err != nil {
		t.Fatal(err)
	}
	_, err := e.db.Exec(ctx, `UPDATE orders SET status='cancelled', cancel_reason='expired' WHERE id=$1`, first)
	if err != nil {
		t.Fatal(err)
	}
	// Emulate a process that applied the increment and lost its response before marking Postgres.
	if err := e.kv.ReleaseOnce(ctx, "sku", 1, fmt.Sprintf("order:%d:%d", first, created.UnixMicro())); err != nil {
		t.Fatal(err)
	}
	for range 2 {
		if err := e.tick(ctx); err != nil {
			t.Fatal(err)
		}
	}
	if value, err := e.kv.Get(ctx, "sku"); err != nil || value != 10 {
		t.Fatalf("KV stock = %d (%v), want 10", value, err)
	}
	var restored int
	err = e.db.QueryRow(ctx, "SELECT count(*) FROM orders WHERE stock_restored_at IS NOT NULL").Scan(&restored)
	if err != nil || restored != 2 {
		t.Fatalf("restored rows = %d (%v), want 2", restored, err)
	}
}

func expiryFixture(t *testing.T, valkey bool, batch int) *Expiry {
	t.Helper()
	_, dsn := testpg.Start(t, 10)
	kind, strategy, stockBox := "postgres", "row_per_unit", "pg"
	var addr, password string
	if valkey {
		kind, strategy, stockBox = "cache_kv", "lua_reservation", "kv"
		addr, password = testinfra.Valkey(t)
	}
	cfg := Config{
		BoxID: "expiry", Expiry: json.RawMessage(fmt.Sprintf(`{"interval_ms":50,"batch":%d}`, batch)),
		Orders: StoreLink{BoxID: "pg"}, Stock: StockLink{BoxID: stockBox, Kind: kind, Strategy: strategy},
	}
	e, err := New(t.Context(), cfg, func(k string) string {
		return map[string]string{"FAILCRAFT_DSN": dsn, "FAILCRAFT_VALKEY": addr, "FAILCRAFT_VALKEY_PASSWORD": password}[k]
	})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(e.Close)
	return e
}

func seedHold(t *testing.T, e *Expiry, unit uint64, expiry time.Duration, withUnit bool) (uint64, time.Time) {
	t.Helper()
	ctx := t.Context()
	var id uint64
	var created time.Time
	err := e.db.QueryRow(ctx, `INSERT INTO orders(req, attempt, buyer, sku, qty, key, status, unit, expires_at)
VALUES($1, 1, 1, 'sku', 1, $2, 'pending', $1, $3) RETURNING id, created_at`, unit, fmt.Sprint(unit), time.Now().Add(expiry)).Scan(&id, &created)
	if err != nil {
		t.Fatal(err)
	}
	if withUnit {
		_, err := e.db.Exec(ctx, "INSERT INTO units(sku,id,status,order_id) VALUES('sku',$1,'reserved',$2)", unit, id)
		if err != nil {
			t.Fatal(err)
		}
	}
	return id, created
}

func holdState(t *testing.T, e *Expiry, id uint64) (string, string) {
	t.Helper()
	var order, unit string
	err := e.db.QueryRow(t.Context(), `SELECT orders.status, units.status FROM orders
JOIN units ON orders.sku = units.sku AND orders.unit = units.id WHERE orders.id = $1`, id).Scan(&order, &unit)
	if err != nil {
		t.Fatal(err)
	}
	return order, unit
}
