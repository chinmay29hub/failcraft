package checkout

import (
	"context"
	"errors"
	"fmt"

	"github.com/jackc/pgx/v5"
)

// Units keeps one row for each unit of stock. Each order claims one unit until confirmation
// or compensation, and a direct order marks its unit sold in the purchase transaction.
type Units struct{ *Store }

const (
	sqlClaimUnit  = `SELECT id FROM units WHERE sku = $1 AND status = 'free' ORDER BY id LIMIT 1 FOR UPDATE`
	sqlInsertUnit = `INSERT INTO orders (req, attempt, buyer, sku, qty, key, slot, unit, status, confirmed_at)
		VALUES ($1, $2, $3, $4, 1, $5, CASE WHEN $6::boolean THEN 1 END, $7,
		CASE WHEN $8::boolean THEN 'confirmed' ELSE 'pending' END,
		CASE WHEN $8::boolean THEN clock_timestamp() END) RETURNING id`
)

func (u *Units) Reserve(ctx context.Context, a Attempt) Result {
	if a.Qty != 1 {
		return Result{Outcome: "error", Code: "bad_request"}
	}
	var res Result
	err := u.inTx(ctx, func(tx pgx.Tx) (err error) {
		res, err = u.reserve(ctx, tx, a)
		return err
	})
	return reserveResult(res, err)
}

func (u *Units) reserve(ctx context.Context, tx pgx.Tx, a Attempt) (Result, error) {
	if exceeded, err := u.limitExceeded(ctx, tx, a); err != nil || exceeded {
		return Result{Outcome: "limit_exceeded"}, err
	}
	unit, err := u.claim(ctx, tx, a.SKU)
	if errors.Is(err, pgx.ErrNoRows) {
		return Result{Outcome: "sold_out"}, nil
	}
	if err != nil {
		return Result{}, err
	}
	if err := u.appTime(ctx); err != nil {
		return Result{}, err
	}
	var id uint64
	err = tx.QueryRow(ctx, sqlInsertUnit, a.Req, a.Attempt, a.Buyer, a.SKU, a.Key,
		u.Limit == "unique_constraint", unit, u.Direct).Scan(&id)
	if err != nil {
		return Result{}, err
	}
	_, err = tx.Exec(ctx, `UPDATE units SET order_id = $3, status = CASE WHEN $4::boolean THEN 'sold' ELSE 'reserved' END
		WHERE sku = $1 AND id = $2`, a.SKU, unit, id, u.Direct)
	if err != nil {
		return Result{}, err
	}
	return Result{Outcome: "ok", Order: id}, u.stampExpiry(ctx, tx, id)
}

func (u *Units) claim(ctx context.Context, tx pgx.Tx, sku string) (int64, error) {
	var id int64
	for {
		err := tx.QueryRow(ctx, sqlClaimUnit+" SKIP LOCKED", sku).Scan(&id)
		if !errors.Is(err, pgx.ErrNoRows) || u.Strategy.OnEmpty == "sold_out" {
			return id, err
		}
		err = tx.QueryRow(ctx, sqlClaimUnit, sku).Scan(&id)
		if !errors.Is(err, pgx.ErrNoRows) {
			return id, err
		}
		// The row we waited for may have changed. Recheck from a fresh statement before
		// declaring sold out, since another transaction could have freed a different unit.
		var free bool
		if err := tx.QueryRow(ctx, `SELECT EXISTS (SELECT FROM units WHERE sku = $1 AND status = 'free')`, sku).Scan(&free); err != nil {
			return 0, err
		}
		if !free {
			return 0, pgx.ErrNoRows
		}
	}
}

func (u *Units) Confirm(ctx context.Context, order uint64, paymentID string) (bool, error) {
	var changed bool
	err := u.inTx(ctx, func(tx pgx.Tx) (err error) {
		changed, err = confirmPendingTx(ctx, tx, order, paymentID)
		if err != nil || !changed {
			return err
		}
		unit, err := tx.Exec(ctx, `UPDATE units SET status = 'sold' FROM orders
			WHERE orders.id = $1 AND units.order_id = orders.id AND units.sku = orders.sku
			AND units.id = orders.unit AND units.status = 'reserved'`, order)
		if err != nil {
			return err
		}
		if unit.RowsAffected() != 1 {
			return fmt.Errorf("confirm order %d: reserved unit missing", order)
		}
		return nil
	})
	return changed && err == nil, err
}

func (u *Units) Cancel(ctx context.Context, order uint64, reason string) error {
	return u.cancelAndRestore(ctx, order, reason)
}
