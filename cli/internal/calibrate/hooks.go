package calibrate

import (
	"context"
	"errors"
	"time"

	"github.com/HdrHistogram/hdrhistogram-go"
	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"
)

// Statement measures a point read in a transaction, excluding the transaction boundaries.
func Statement(ctx context.Context, pool *pgxpool.Pool, concurrency, ops int) (Measurement, error) {
	return bench(ctx, pool, "stmt_ns", concurrency, ops, func(ctx context.Context, c *pgxpool.Conn, h *hdrhistogram.Histogram) error {
		tx, err := c.Begin(ctx)
		if err != nil {
			return err
		}
		defer rollbackHook(ctx, tx)

		var stock int64
		start := time.Now()
		if err := tx.QueryRow(ctx, "SELECT stock FROM skus WHERE id = $1", sku).Scan(&stock); err != nil {
			return err
		}
		elapsed := time.Since(start)
		if err := tx.Commit(ctx); err != nil {
			return err
		}
		record(h, elapsed)
		return nil
	})
}

// Commit measures commit after a write to the benchmark row.
func Commit(ctx context.Context, pool *pgxpool.Pool, concurrency, ops int) (Measurement, error) {
	return bench(ctx, pool, "commit_ns", concurrency, ops, func(ctx context.Context, c *pgxpool.Conn, h *hdrhistogram.Histogram) error {
		tx, err := c.Begin(ctx)
		if err != nil {
			return err
		}
		defer rollbackHook(ctx, tx)

		tag, err := tx.Exec(ctx, "UPDATE skus SET stock = stock WHERE id = $1", sku)
		if err != nil {
			return err
		}
		if tag.RowsAffected() != 1 {
			return errors.New("calibrate: the benchmark sku is gone")
		}
		start := time.Now()
		if err := tx.Commit(ctx); err != nil {
			return err
		}
		record(h, time.Since(start))
		return nil
	})
}

func rollbackHook(ctx context.Context, tx pgx.Tx) {
	cleanup, cancel := context.WithTimeout(context.WithoutCancel(ctx), cleanupMax)
	defer cancel()
	_ = tx.Rollback(cleanup)
}
