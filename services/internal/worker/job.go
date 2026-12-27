package worker

import (
	"context"
	"errors"
	"fmt"
	"math/rand/v2"
	"time"

	"github.com/jackc/pgx/v5"

	"github.com/chinmay29hub/failcraft/services/internal/mq"
	"github.com/chinmay29hub/failcraft/services/internal/stock"
)

var errCrash = errors.New("simulated worker crash")

func (w *Worker) execute(ctx context.Context, message mq.Message, rng *rand.Rand, stage int) (string, error) {
	id, outcome := message.Order, "ok"
	switch message.Type {
	case "order_requested":
		if message.Key == "" || message.SKU == "" || message.Qty == 0 {
			return "", errors.New("invalid order request")
		}
		var duplicate bool
		var err error
		var previous time.Duration
		for attempt := uint32(1); ; attempt++ {
			sqlCtx, cancel := w.sqlContext(ctx)
			id, duplicate, err = w.insert(sqlCtx, message)
			cancel()
			if err == nil {
				break
			}
			previous = retryDelay(w.policy.Retry, attempt, previous, rng)
			if attempt >= w.policy.Retry.MaxAttempts || !wait(ctx, previous) {
				return "", err
			}
		}
		if duplicate {
			outcome = "duplicate"
		}
	case "order_created":
		if id == 0 {
			return "", errors.New("invalid created order")
		}
	default:
		return "", errors.New("unknown worker message type")
	}

	if stage == 3 {
		return "", errCrash
	}
	var orderStatus, paymentID, cancelReason, refundID string
	sqlCtx, cancel := w.sqlContext(ctx)
	err := w.db.QueryRow(sqlCtx, `SELECT status, COALESCE(payment_id, ''), COALESCE(cancel_reason, ''), COALESCE(refund_id, '')
FROM orders WHERE id = $1`, id).Scan(&orderStatus, &paymentID, &cancelReason, &refundID)
	cancel()
	if err != nil {
		return "", err
	}
	// A delivery for an already expired order can still capture in the model.
	lateDelivery := orderStatus == "cancelled" && cancelReason == "expired" && refundID == "" &&
		w.pay != nil && message.Type == "order_created"
	if orderStatus != "pending" && !lateDelivery {
		if orderStatus == "cancelled" && w.kv != nil {
			return outcome, stock.RestoreCancelledKV(ctx, w.db, w.kv, "payment_failed", 100)
		}
		if orderStatus == "confirmed" && w.pay != nil && w.cfg.Payment.Capture == "delayed" && paymentID != "" {
			return outcome, w.capture(ctx, id, paymentID)
		}
		return outcome, nil
	}
	if w.pay == nil {
		_, err := w.confirm(ctx, id, "")
		return outcome, err
	}

	reply, unknown, err := w.charge(ctx, id, message, rng)
	if ctx.Err() != nil {
		return "", ctx.Err()
	}
	if err != nil || reply.Status == "declined" || reply.Status == "failed" {
		if unknown && w.cfg.Orders.Expiry {
			return outcome, nil
		}
		if cancelErr := w.cancelOrder(ctx, id); cancelErr != nil {
			return "", cancelErr
		}
		return "failed", nil
	}
	if reply.Status == "pending" {
		return outcome, nil
	}
	confirmed, err := w.confirm(ctx, id, reply.ID)
	if err != nil {
		return "", err
	}
	if !confirmed && reply.Status == "captured" {
		if err := w.refundCancelled(ctx, id, reply.ID); err != nil {
			return "", err
		}
	}
	if confirmed && reply.Status == "authorized" {
		return outcome, w.capture(ctx, id, reply.ID)
	}
	return outcome, nil
}

func (w *Worker) capture(ctx context.Context, order uint64, id string) error {
	if !wait(ctx, time.Duration(w.cfg.Payment.CaptureAfterMS)*time.Millisecond) {
		return ctx.Err()
	}
	return w.pay.transition(ctx, "capture", id, order)
}

func (w *Worker) sqlContext(ctx context.Context) (context.Context, context.CancelFunc) {
	if w.policy.DBTimeoutMS == 0 {
		return context.WithCancel(ctx)
	}
	return context.WithTimeout(ctx, time.Duration(w.policy.DBTimeoutMS)*time.Millisecond)
}

func (w *Worker) insert(ctx context.Context, msg mq.Message) (uint64, bool, error) {
	var id uint64
	err := pgx.BeginFunc(ctx, w.db, func(tx pgx.Tx) error {
		err := tx.QueryRow(ctx, `INSERT INTO orders(req,attempt,buyer,sku,qty,key,status,dedupe)
VALUES($1,$2,$3,$4,$5,$6,'pending',$7)
ON CONFLICT (key) WHERE dedupe DO NOTHING RETURNING id`,
			msg.Req, msg.Attempt, msg.Buyer, msg.SKU, msg.Qty, msg.Key, w.policy.Idempotent).Scan(&id)
		if err != nil || !w.cfg.Orders.Expiry {
			return err
		}
		return stock.StampExpiry(ctx, tx, w.windowMS, id)
	})
	if errors.Is(err, pgx.ErrNoRows) && w.policy.Idempotent {
		err = w.db.QueryRow(ctx, "SELECT id FROM orders WHERE key = $1 AND dedupe", msg.Key).Scan(&id)
		return id, err == nil, err
	}
	return id, false, err
}

func (w *Worker) confirm(ctx context.Context, order uint64, id string) (bool, error) {
	ctx, cancel := w.sqlContext(ctx)
	defer cancel()
	var updated bool
	err := pgx.BeginFunc(ctx, w.db, func(tx pgx.Tx) error {
		tag, err := tx.Exec(ctx, `UPDATE orders SET status = 'confirmed', confirmed_at = clock_timestamp(),
payment_id = NULLIF($2, '') WHERE id = $1 AND status = 'pending'`, order, id)
		updated = err == nil && tag.RowsAffected() != 0
		if !updated || w.strategy() != "row_per_unit" {
			return err
		}
		tag, err = tx.Exec(ctx, "UPDATE units SET status='sold' WHERE order_id=$1 AND status='reserved'", order)
		if err == nil && tag.RowsAffected() != 1 {
			return fmt.Errorf("confirm order %d: expected one reserved unit", order)
		}
		return err
	})
	return updated && err == nil, err
}

func (w *Worker) cancelOrder(ctx context.Context, id uint64) error {
	dbCtx, cancel := w.sqlContext(ctx)
	err := pgx.BeginFunc(dbCtx, w.db, func(tx pgx.Tx) error {
		tag, err := tx.Exec(dbCtx, `UPDATE orders SET status = 'cancelled', cancelled_at = clock_timestamp(),
cancel_reason = 'payment_failed' WHERE id = $1 AND status = 'pending'`, id)
		if err != nil || tag.RowsAffected() == 0 || w.kv != nil {
			return err
		}
		return stock.RestoreTx(dbCtx, tx, w.strategy(), id)
	})
	cancel()
	if err == nil && w.kv != nil {
		return stock.RestoreCancelledKV(ctx, w.db, w.kv, "payment_failed", 100)
	}
	return err
}

func (w *Worker) refundCancelled(ctx context.Context, order uint64, id string) error {
	var status string
	if err := w.db.QueryRow(ctx, "SELECT status FROM orders WHERE id=$1", order).Scan(&status); err != nil || status != "cancelled" {
		return err
	}
	if err := w.pay.transition(ctx, "refund", id, order); err != nil {
		return err
	}
	_, err := w.db.Exec(ctx, "UPDATE orders SET refund_id = $2 WHERE id = $1 AND status = 'cancelled' AND refund_id IS NULL", order, id)
	return err
}

func (w *Worker) strategy() string {
	if w.cfg.Stock != nil && w.cfg.Stock.Strategy != "" {
		return w.cfg.Stock.Strategy
	}
	return w.cfg.Orders.Strategy
}
