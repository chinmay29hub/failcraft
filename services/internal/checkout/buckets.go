package checkout

import (
	"context"
	"errors"
	"time"

	"github.com/jackc/pgx/v5"
)

// Buckets probes the configured number of stock buckets inside one purchase transaction.
type Buckets struct {
	*Store
	rand func() uint64
}

const (
	sqlBucketTake = `UPDATE stock_buckets SET stock = stock - $3
		WHERE sku = $1 AND bucket = $2 AND stock >= $3 RETURNING stock, clock_timestamp()`
	sqlBucketInsert = `INSERT INTO orders (req, attempt, buyer, sku, qty, key, slot, bucket,
		wrote_stock, wrote_at, status, confirmed_at) VALUES ($1, $2, $3, $4, $5, $6,
		CASE WHEN $7::boolean THEN 1 END, $8, $9, $10,
		CASE WHEN $11::boolean THEN 'confirmed' ELSE 'pending' END,
		CASE WHEN $11::boolean THEN clock_timestamp() END) RETURNING id`
)

func (b *Buckets) Reserve(ctx context.Context, a Attempt) Result {
	var res Result
	err := b.inTx(ctx, func(tx pgx.Tx) (err error) {
		res, err = b.reserve(ctx, tx, a)
		return err
	})
	return reserveResult(res, err)
}

func (b *Buckets) reserve(ctx context.Context, tx pgx.Tx, a Attempt) (Result, error) {
	if exceeded, err := b.limitExceeded(ctx, tx, a); err != nil || exceeded {
		return Result{Outcome: "limit_exceeded"}, err
	}
	count := uint64(b.Strategy.Buckets)
	start := b.rand() % count
	if err := b.appTime(ctx); err != nil {
		return Result{}, err
	}
	for i := range uint64(b.Strategy.Probes) {
		bucket := (start + i) % count
		var wrote int64
		var wroteAt time.Time
		err := tx.QueryRow(ctx, sqlBucketTake, a.SKU, bucket, a.Qty).Scan(&wrote, &wroteAt)
		if errors.Is(err, pgx.ErrNoRows) {
			continue
		}
		if err != nil {
			return Result{}, err
		}
		var id uint64
		err = tx.QueryRow(ctx, sqlBucketInsert, a.Req, a.Attempt, a.Buyer, a.SKU, a.Qty, a.Key,
			b.Limit == "unique_constraint", bucket, wrote, wroteAt, b.Direct).Scan(&id)
		if err != nil {
			return Result{}, err
		}
		return Result{Outcome: "ok", Order: id}, b.stampExpiry(ctx, tx, id)
	}
	return Result{Outcome: "sold_out"}, nil
}

func (b *Buckets) Cancel(ctx context.Context, order uint64, reason string) error {
	return b.cancelAndRestore(ctx, order, reason)
}
