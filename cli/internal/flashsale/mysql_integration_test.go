//go:build integration

package flashsale

import (
	"database/sql"
	"encoding/json"
	"strings"
	"testing"
	"time"

	"github.com/chinmay29hub/failcraft/cli/internal/testmysql"
)

// TestMySQLClient shares one container between the checks: a MySQL boots in seconds, a container per test would take minutes.
func TestMySQLClient(t *testing.T) {
	hp := testmysql.Start(t, "../images/images.json")
	dsn := MySQLRootDSN(hp, testmysql.Password)
	if err := MigrateMySQL(t.Context(), dsn, "abcdef0123456789"); err != nil {
		t.Fatal(err)
	}
	if err := MigrateMySQL(t.Context(), dsn, "abcdef0123456789"); err != nil { // idempotent
		t.Fatalf("second migrate: %v", err)
	}
	c, err := OpenMySQL(t.Context(), dsn)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = c.Close() })
	scenario := json.RawMessage(`{"skus":[{"id":"sku-0","stock":5,"per_user_limit":1}]}`)

	t.Run("TestMySQLSecondRunStartsClean", func(t *testing.T) {
		db, _ := sql.Open("mysql", dsn)
		defer db.Close()
		if err := c.Reset(t.Context(), scenario); err != nil {
			t.Fatal(err)
		}
		for _, q := range []string{
			"INSERT INTO orders (req, attempt, buyer, sku, qty, `key`, status) VALUES (1, 1, 1, 'sku-0', 1, 'k', 'confirmed')",
			"INSERT INTO idempotency_keys (`key`, status) VALUES ('k', 'in_flight')",
			"UPDATE skus SET stock = 0",
		} {
			if _, err := db.Exec(q); err != nil {
				t.Fatal(err)
			}
		}
		if err := c.Reset(t.Context(), scenario); err != nil {
			t.Fatal(err)
		}
		for q, want := range map[string]int64{"SELECT stock FROM skus": 5, "SELECT COUNT(*) FROM orders": 0, "SELECT COUNT(*) FROM idempotency_keys": 0} {
			var n int64
			if err := db.QueryRow(q).Scan(&n); err != nil || n != want {
				t.Errorf("%s = %d, %v; want %d", q, n, err, want)
			}
		}
	})

	t.Run("gauges and snapshot", func(t *testing.T) {
		db, _ := sql.Open("mysql", dsn)
		defer db.Close()
		if err := c.Reset(t.Context(), scenario); err != nil {
			t.Fatal(err)
		}
		// Two confirmed orders for the single unit's stock of 5, one of them cancelled out of the live count.
		for _, q := range []string{
			"UPDATE skus SET stock = 3",
			"INSERT INTO orders (req, attempt, buyer, sku, qty, `key`, status, read_stock, read_at, confirmed_at) VALUES (1, 1, 1, 'sku-0', 2, 'a', 'confirmed', 5, SYSDATE(6), SYSDATE(6))",
			"INSERT INTO orders (req, attempt, buyer, sku, qty, `key`, status) VALUES (2, 1, 2, 'sku-0', 1, 'b', 'cancelled')",
		} {
			if _, err := db.Exec(q); err != nil {
				t.Fatal(err)
			}
		}
		g, err := c.Gauges(t.Context(), "mysql")
		if err != nil {
			t.Fatal(err)
		}
		for id, want := range map[string]float64{
			MetricID("stock_remaining", "sku", "sku-0"): 3, MetricID("stock_true", "sku", "sku-0"): 3, MetricID("oversold_units", "sku", "sku-0"): 0,
		} {
			if g[id] != want {
				t.Errorf("%s = %v, want %v", id, g[id], want)
			}
		}
		off, err := c.ClockOffset(t.Context())
		if err != nil || off > time.Minute || off < -time.Minute {
			t.Fatalf("clock offset = %v, %v", off, err)
		}
		snap, err := c.Snapshot(t.Context(), time.Now().Add(-time.Second), off)
		if err != nil {
			t.Fatal(err)
		}
		if len(snap.SKUs) != 1 || snap.SKUs[0].Stock != 3 || snap.SKUs[0].StockInitial != 5 || len(snap.Orders) != 2 {
			t.Fatalf("snapshot = %+v", snap)
		}
		o := snap.Orders[0]
		if o.Status != "confirmed" || o.ReadStock == nil || *o.ReadStock != 5 || o.ConfirmedNs == nil || o.CreatedNs == 0 {
			t.Errorf("order 0 = %+v", o)
		}
		if snap.Orders[1].ReadStock != nil || snap.Orders[1].ConfirmedNs != nil {
			t.Errorf("order 1 = %+v, want no read stock and no confirmation", snap.Orders[1])
		}
	})

	t.Run("run lock", func(t *testing.T) {
		other, err := OpenMySQL(t.Context(), dsn)
		if err != nil {
			t.Fatal(err)
		}
		defer other.Close()
		if ok, err := c.Lock(t.Context()); !ok || err != nil {
			t.Fatalf("first lock = %v, %v", ok, err)
		}
		if ok, err := other.Lock(t.Context()); ok || err != nil {
			t.Fatalf("second lock = %v, %v; want busy", ok, err)
		}
		c.Unlock(t.Context())
		if ok, err := other.Lock(t.Context()); !ok || err != nil {
			t.Fatalf("lock after unlock = %v, %v", ok, err)
		}
	})
}

func TestOwnMySQLLifecycle(t *testing.T) {
	hp := testmysql.Start(t, "../images/images.json")
	o, err := ParseOwnMySQL(t.Context(), "root:"+testmysql.Password+"@tcp("+hp+")/", SystemLookup)
	if err != nil {
		t.Fatal(err)
	}
	db, _ := sql.Open("mysql", o.dsn(""))
	defer db.Close()
	if _, err := db.Exec("DROP DATABASE IF EXISTS " + MySQLDatabase); err != nil { // the harness pre-creates it
		t.Fatal(err)
	}
	f, err := InspectOwnMySQL(t.Context(), o)
	if err != nil || f.Schema != SchemaAbsent || f.Refusal() != nil {
		t.Fatalf("fresh: %+v, %v", f, err)
	}
	for range 2 { // idempotent
		if err := MigrateOwnMySQL(t.Context(), o); err != nil {
			t.Fatal(err)
		}
	}
	if f, _ = InspectOwnMySQL(t.Context(), o); f.Schema != SchemaOurs {
		t.Fatalf("after migrate: %+v", f)
	}
	if err := PurgeOwnMySQL(t.Context(), o); err != nil {
		t.Fatal(err)
	}
	if f, _ = InspectOwnMySQL(t.Context(), o); f.Schema != SchemaAbsent {
		t.Fatalf("after purge: %+v", f)
	}
	if _, err := db.Exec("CREATE DATABASE " + MySQLDatabase); err != nil { // a foreign database
		t.Fatal(err)
	}
	if err := MigrateOwnMySQL(t.Context(), o); err == nil || !strings.Contains(err.Error(), "not created by Failcraft") {
		t.Errorf("migrate over a foreign database: %v", err)
	}
	if err := PurgeOwnMySQL(t.Context(), o); err == nil {
		t.Error("purge dropped a foreign database")
	}
}
