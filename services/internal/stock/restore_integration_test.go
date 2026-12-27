//go:build integration

package stock

import (
	"context"
	"testing"

	"github.com/jackc/pgx/v5"

	"github.com/chinmay29hub/failcraft/services/internal/testpg"
)

func TestRestoreTx(t *testing.T) {
	_, dsn := testpg.Start(t, 10)
	ctx := t.Context()
	conn, err := pgx.Connect(ctx, dsn)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = conn.Close(context.Background()) })
	exec := func(sql string, args ...any) {
		t.Helper()
		if _, err := conn.Exec(ctx, sql, args...); err != nil {
			t.Fatal(err)
		}
	}
	num := func(sql string) int64 {
		t.Helper()
		var n int64
		if err := conn.QueryRow(ctx, sql).Scan(&n); err != nil {
			t.Fatal(err)
		}
		return n
	}
	exec("INSERT INTO skus (id, stock, stock_initial) VALUES ('sku-0', 2, 3)")
	exec("INSERT INTO stock_buckets (sku, bucket, stock) VALUES ('sku-0', 0, 2), ('sku-0', 1, 3)")
	var order uint64
	err = conn.QueryRow(ctx, `INSERT INTO orders (req, attempt, buyer, sku, qty, key, status, bucket, unit)
		VALUES (1, 1, 1, 'sku-0', 1, 'restore', 'cancelled', 1, 9) RETURNING id`).Scan(&order)
	if err != nil {
		t.Fatal(err)
	}
	exec(`INSERT INTO units (sku, id, status, order_id) VALUES
		('sku-0', 9, 'reserved', $1), ('sku-0', 10, 'reserved', $1::bigint + 1)`, order)
	restore := func(kind string) {
		t.Helper()
		if err := pgx.BeginFunc(ctx, conn, func(tx pgx.Tx) error { return RestoreTx(ctx, tx, kind, order) }); err != nil {
			t.Fatal(err)
		}
	}
	restore("conditional_update")
	if n := num("SELECT stock FROM skus WHERE id = 'sku-0'"); n != 3 {
		t.Errorf("SKU stock %d, want 3", n)
	}
	restore("optimistic")
	if n := num("SELECT count(*) FROM skus WHERE id = 'sku-0' AND stock = 4 AND version = 1"); n != 1 {
		t.Errorf("optimistic restore must replenish stock and invalidate earlier version reads")
	}
	restore("bucketed")
	if n := num("SELECT count(*) FROM stock_buckets WHERE (bucket = 0 AND stock = 2) OR (bucket = 1 AND stock = 4)"); n != 2 {
		t.Errorf("bucket 0 must remain at 2 and bucket 1 must increase to 4")
	}
	restore("row_per_unit")
	if n := num(`SELECT count(*) FROM units WHERE (id = 9 AND status = 'free' AND order_id IS NULL)
		OR (id = 10 AND status = 'reserved' AND order_id IS NOT NULL)`); n != 2 {
		t.Errorf("only the restored order's unit must be free and unlinked")
	}
}
