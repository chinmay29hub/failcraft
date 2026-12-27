package reconciler

import (
	"context"
	"errors"
	"fmt"

	"github.com/jackc/pgx/v5"

	"github.com/chinmay29hub/failcraft/services/internal/stock"
)

func (r *Reconciler) repairStock(ctx context.Context) error {
	rows, err := r.db.Query(ctx, "SELECT id, stock_initial FROM skus ORDER BY id")
	if err != nil {
		return err
	}
	type sku struct {
		id      string
		initial int64
	}
	skus, err := pgx.CollectRows(rows, func(row pgx.CollectableRow) (sku, error) {
		var item sku
		err := row.Scan(&item.id, &item.initial)
		return item, err
	})
	if err != nil {
		return err
	}
	for _, item := range skus {
		old, err := r.kv.Get(ctx, item.id)
		if err != nil {
			return err
		}
		var claimed int64
		err = r.db.QueryRow(ctx, `SELECT COALESCE(sum(qty), 0) FROM orders WHERE sku = $1 AND (
    status IN ('pending', 'confirmed') OR
    (status = 'cancelled' AND cancel_reason IN ('expired', 'reconciler', 'payment_failed') AND stock_restored_at IS NULL)
)`, item.id).Scan(&claimed)
		if err != nil {
			return err
		}
		target := item.initial - claimed
		if old != target {
			changed, err := r.kv.CompareAndSet(ctx, item.id, old, target)
			if err != nil {
				return err
			}
			if changed {
				r.metrics.Inc(r.counter("stock"), 1)
			}
		}
	}
	return nil
}

func (r *Reconciler) repairPayments(ctx context.Context) error {
	const batch = 100
	type order struct {
		id     uint64
		status string
	}
	var after uint64
	var firstErr error
	for {
		rows, err := r.db.Query(ctx, `SELECT id, status FROM orders WHERE id > $1 AND (
  (status = 'pending' AND created_at <= statement_timestamp() - $2::bigint * interval '1 millisecond') OR
  (status = 'cancelled' AND refund_id IS NULL)
)
ORDER BY id LIMIT $3`, after, int64(r.policy.SettleAfterMS), batch)
		if err != nil {
			return errors.Join(firstErr, err)
		}
		orders, err := pgx.CollectRows(rows, func(row pgx.CollectableRow) (order, error) {
			var value order
			err := row.Scan(&value.id, &value.status)
			return value, err
		})
		if err != nil {
			return errors.Join(firstErr, err)
		}
		for _, order := range orders {
			if err := ctx.Err(); err != nil {
				return errors.Join(firstErr, err)
			}
			if err := r.repairPayment(ctx, order.id, order.status); err != nil && firstErr == nil {
				firstErr = fmt.Errorf("reconcile order %d: %w", order.id, err)
			}
			after = order.id
		}
		if len(orders) < batch {
			return firstErr
		}
	}
}

func (r *Reconciler) repairPayment(ctx context.Context, order uint64, status string) error {
	pay, err := r.pay.latest(ctx, order)
	if err != nil {
		return err
	}
	if status == "cancelled" {
		switch pay.Status {
		case "captured":
			if err := r.pay.refund(ctx, pay.ID); err != nil {
				return err
			}
		case "refunded":
		default:
			return nil
		}
		tag, err := r.db.Exec(ctx, "UPDATE orders SET refund_id = $2 WHERE id = $1 AND status = 'cancelled' AND refund_id IS NULL", order, pay.ID)
		if err == nil && tag.RowsAffected() != 0 {
			r.metrics.Inc(r.counter("refund"), 1)
		}
		return err
	}
	switch pay.Status {
	case "captured":
		return r.settle(ctx, order, pay.ID, true)
	case "", "failed", "declined", "voided":
		return r.settle(ctx, order, "", false)
	default:
		return nil // An authorization or asynchronous payment may still settle.
	}
}

func (r *Reconciler) settle(ctx context.Context, order uint64, paymentID string, confirm bool) error {
	var updated bool
	err := pgx.BeginFunc(ctx, r.db, func(tx pgx.Tx) error {
		if confirm {
			tag, err := tx.Exec(ctx, `UPDATE orders SET status = 'confirmed', confirmed_at = clock_timestamp(),
payment_id = $2 WHERE id = $1 AND status = 'pending'`, order, paymentID)
			updated = err == nil && tag.RowsAffected() != 0
			if !updated || r.strategy != "row_per_unit" {
				return err
			}
			tag, err = tx.Exec(ctx, `UPDATE units SET status = 'sold' WHERE order_id = $1 AND status = 'reserved'`, order)
			if err == nil && tag.RowsAffected() != 1 {
				return fmt.Errorf("confirm order %d: expected one reserved unit", order)
			}
			return err
		}
		tag, err := tx.Exec(ctx, `UPDATE orders SET status = 'cancelled', cancelled_at = clock_timestamp(),
cancel_reason = 'reconciler' WHERE id = $1 AND status = 'pending'`, order)
		updated = err == nil && tag.RowsAffected() != 0
		if !updated || r.kv != nil {
			return err
		}
		return stock.RestoreTx(ctx, tx, r.strategy, order)
	})
	if err == nil && updated {
		kind := "cancel"
		if confirm {
			kind = "confirm"
		}
		r.metrics.Inc(r.counter(kind), 1)
	}
	return err
}
