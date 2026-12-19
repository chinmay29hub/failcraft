//go:build integration

package flashsale

import (
	"encoding/json"
	"slices"
	"testing"
	"time"

	"github.com/jackc/pgx/v5"

	"github.com/chinmay29hub/failcraft/cli/internal/testpg"
)

func TestManagedResetAndSnapshotByLayout(t *testing.T) {
	dsn := testpg.Start(t)
	ctx := t.Context()
	if err := Migrate(ctx, dsn, "abcdef"); err != nil {
		t.Fatal(err)
	}
	conn := connectT(t, dsn)
	scenario := json.RawMessage(`{"skus":[{"id":"sku","stock":5}]}`)
	reset := func(layout Layout, buckets int) {
		t.Helper()
		if err := ResetForLayout(ctx, conn, scenario, layout, buckets); err != nil {
			t.Fatal(err)
		}
	}
	expect := func(layout Layout, stock int64, cache map[string]int64) {
		t.Helper()
		snap, err := SnapshotForLayout(ctx, conn, time.Now(), 0, layout, cache)
		if err != nil {
			t.Fatal(err)
		}
		if len(snap.SKUs) != 1 || snap.SKUs[0].Stock != stock || snap.SKUs[0].StockInitial != 5 {
			t.Fatalf("snapshot for %q = %+v, want stock %d", layout, snap.SKUs, stock)
		}
		if cached, ok := cache["sku"]; ok {
			if snap.SKUs[0].Cache == nil || *snap.SKUs[0].Cache != cached {
				t.Fatalf("cache snapshot = %+v, want %d", snap.SKUs[0], cached)
			}
		} else if snap.SKUs[0].Cache != nil {
			t.Fatalf("unexpected cache in %q: %+v", layout, snap.SKUs[0])
		}
	}
	reset(LayoutUnits, 0)
	expect(LayoutUnits, 5, nil)
	mustExec(t, conn, `UPDATE units SET status='sold' WHERE id=0;
INSERT INTO orders(req,attempt,buyer,sku,qty,key,status) VALUES(1,1,1,'sku',1,'a','confirmed');
INSERT INTO outbox(order_id,payload) VALUES(1,'{}')`)
	expect(LayoutUnits, 4, nil)

	reset(LayoutBuckets, 3)
	rows, err := conn.Query(ctx, "SELECT stock FROM stock_buckets ORDER BY bucket")
	if err != nil {
		t.Fatal(err)
	}
	values, err := pgx.CollectRows(rows, pgx.RowTo[int64])
	if err != nil || !slices.Equal(values, []int64{2, 2, 1}) {
		t.Fatalf("bucket seed = %v (%v), want [2 2 1]", values, err)
	}
	mustExec(t, conn, "UPDATE stock_buckets SET stock=stock-1 WHERE bucket=0")
	expect(LayoutBuckets, 4, nil)
	var leftovers int
	err = conn.QueryRow(ctx, "SELECT (SELECT count(*) FROM orders) + (SELECT count(*) FROM units) + (SELECT count(*) FROM outbox)").Scan(&leftovers)
	if err != nil || leftovers != 0 {
		t.Fatalf("async state after reset = %d (%v)", leftovers, err)
	}
	var orderID uint64
	err = conn.QueryRow(ctx, `INSERT INTO orders(req,attempt,buyer,sku,qty,key,status)
VALUES(1,1,1,'sku',1,'b','pending') RETURNING id`).Scan(&orderID)
	if err != nil || orderID != 1 {
		t.Fatalf("first order ID after reset = %d (%v)", orderID, err)
	}

	reset(LayoutKV, 0)
	expect(LayoutKV, 5, map[string]int64{"sku": 3})
}
