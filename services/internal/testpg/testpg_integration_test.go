//go:build integration

package testpg

import (
	"context"
	"errors"
	"testing"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgconn"
)

func TestAsyncMigrationsGrantAppAccess(t *testing.T) {
	_, appDSN := Start(t, 10)
	ctx := t.Context()
	conn, err := pgx.Connect(ctx, appDSN)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = conn.Close(context.WithoutCancel(ctx)) })

	for _, statement := range []string{
		"INSERT INTO units (sku, id, status) VALUES ('sku', 1, 'free')",
		"INSERT INTO stock_buckets (sku, bucket, stock) VALUES ('sku', 0, 1)",
		"INSERT INTO outbox (order_id, payload) VALUES (1, '{}')",
	} {
		if _, err := conn.Exec(ctx, statement); err != nil {
			t.Fatalf("%s: %v", statement, err)
		}
	}

	const insert = `INSERT INTO orders (req, attempt, buyer, sku, qty, key, status, dedupe)
VALUES (1, 1, 1, 'sku', 1, 'key', 'pending', $1)`
	for _, dedupe := range []bool{false, false, true} {
		if _, err := conn.Exec(ctx, insert, dedupe); err != nil {
			t.Fatalf("insert with dedupe=%v: %v", dedupe, err)
		}
	}
	_, err = conn.Exec(ctx, insert, true)
	var pgErr *pgconn.PgError
	if !errors.As(err, &pgErr) || pgErr.Code != "23505" || pgErr.ConstraintName != "orders_dedupe_key" {
		t.Fatalf("expected duplicate dedupe key, got %v", err)
	}
}
