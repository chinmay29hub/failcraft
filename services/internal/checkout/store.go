// Package checkout is the real-mode checkout service: purchase transactions against Postgres.
package checkout

import (
	"context"
	"errors"
	"time"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"
)

// Store runs the purchase, confirm and cancel transactions with one stock strategy (P2a D5–D9).
type Store struct {
	Pool      *pgxpool.Pool
	Strategy  Strategy
	Iso       pgx.TxIsoLevel
	Limit     string                   // none | naive | unique_constraint
	Direct    bool                     // no payment link: insert the order as confirmed (P2a D5)
	AppTime   func() time.Duration     // one app_time sample; called once per transaction where P2a places it (A7); nil = none
	OnAcquire func(wait time.Duration) // every connection acquisition, 0 included (pool_wait_ns); nil = none

	waitAppTime  func(context.Context) error // app work provided by the server's stock factory
	expiryWindow func() uint64               // current reset's payment window, nil when expiry is disabled
}

// Attempt is one purchase attempt of a buyer.
type Attempt struct {
	Req     uint64
	Attempt uint32
	Buyer   uint32
	SKU     string
	Qty     uint32
	Key     string
}

// Result is a Reserve outcome: ok (order pending, or confirmed when Direct) | sold_out | limit_exceeded | error.
type Result struct {
	Outcome string
	Order   uint64
	Code    string
}

// Only these constant strings vary by strategy; every value is a parameter.
const (
	sqlCount = `SELECT (SELECT per_user_limit FROM skus WHERE id = $2), coalesce(sum(qty), 0)
		FROM orders WHERE buyer = $1 AND sku = $2 AND status <> 'cancelled'`
	sqlRead = `SELECT stock, version, clock_timestamp() FROM skus WHERE id = $1`
	// clock_timestamp() outside the locking subquery is taken after the lock is granted.
	sqlReadLocked = `SELECT stock, version, clock_timestamp()
		FROM (SELECT stock, version FROM skus WHERE id = $1 FOR UPDATE) locked`
	sqlWrite          = `UPDATE skus SET stock = $2 WHERE id = $1 RETURNING clock_timestamp()`
	sqlWriteVersioned = `UPDATE skus SET stock = $2, version = version + 1 WHERE id = $1 AND version = $3
		RETURNING clock_timestamp()`
	sqlTake   = `UPDATE skus SET stock = stock - $2 WHERE id = $1 AND stock >= $2 RETURNING stock, clock_timestamp()`
	sqlGive   = `UPDATE skus SET stock = stock + $2 WHERE id = $1`
	sqlInsert = `INSERT INTO orders (req, attempt, buyer, sku, qty, key, slot, read_stock, wrote_stock, read_at, wrote_at,
		status, confirmed_at) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11,
		CASE WHEN $12::boolean THEN 'confirmed' ELSE 'pending' END, CASE WHEN $12::boolean THEN clock_timestamp() END)
		RETURNING id`
	sqlConfirm = `UPDATE orders SET status = 'confirmed', confirmed_at = clock_timestamp(), payment_id = $2
		WHERE id = $1 AND status = 'pending'`
	sqlCancel = `UPDATE orders SET status = 'cancelled', cancelled_at = clock_timestamp()
		WHERE id = $1 AND status = 'pending' RETURNING sku, qty`
	sqlCancelWithReason = `UPDATE orders SET status = 'cancelled', cancelled_at = clock_timestamp(),
		cancel_reason = NULLIF($2, '') WHERE id = $1 AND status = 'pending' RETURNING sku, qty`
)

// Reserve runs exactly one purchase transaction at s.Iso, acquire included. It never returns a Go
// error: failures are outcome error with a code (conflict: the caller re-runs it after a backoff).
func (s *Store) Reserve(ctx context.Context, a Attempt) Result {
	var res Result
	err := s.inTx(ctx, func(tx pgx.Tx) (err error) {
		res, err = s.reserve(ctx, tx, a)
		return err
	})
	return reserveResult(res, err)
}

func reserveResult(res Result, err error) Result {
	if err == nil {
		return res
	}
	code := codeOf(err)
	if code == "unique_violation" { // the slot index refused a second order: never retried (P2a D7)
		return Result{Outcome: "limit_exceeded", Code: code}
	}
	return Result{Outcome: "error", Code: code}
}

// reserve is the purchase program. A nil error commits, so the sold_out and limit_exceeded
// decisions commit too; an error (errConflict included) rolls back.
func (s *Store) reserve(ctx context.Context, tx pgx.Tx, a Attempt) (Result, error) {
	qty := int64(a.Qty)
	if exceeded, err := s.limitExceeded(ctx, tx, a); err != nil || exceeded {
		return Result{Outcome: "limit_exceeded"}, err
	}
	var (
		read    *int64
		readAt  *time.Time
		wrote   int64
		wroteAt time.Time
	)
	if s.Strategy.Kind == "conditional_update" {
		if err := s.appTime(ctx); err != nil {
			return Result{}, err
		}
		err := tx.QueryRow(ctx, sqlTake, a.SKU, qty).Scan(&wrote, &wroteAt)
		if errors.Is(err, pgx.ErrNoRows) {
			return Result{Outcome: "sold_out"}, nil
		}
		if err != nil {
			return Result{}, err
		}
	} else {
		v, version, at, err := s.read(ctx, tx, a.SKU)
		if err != nil {
			return Result{}, err
		}
		if err := s.appTime(ctx); err != nil {
			return Result{}, err
		}
		if v < qty {
			return Result{Outcome: "sold_out"}, nil
		}
		read, readAt, wrote = &v, &at, v-qty
		if wroteAt, err = s.write(ctx, tx, a.SKU, wrote, version); err != nil {
			return Result{}, err
		}
	}
	var slot *int32
	if s.Limit == "unique_constraint" { // P2a validation guarantees limit 1 (P2a-5)
		slot = new(int32(1))
	}
	var id uint64
	err := tx.QueryRow(ctx, sqlInsert, a.Req, a.Attempt, a.Buyer, a.SKU, qty, a.Key, slot, read, wrote, readAt, wroteAt,
		s.Direct).Scan(&id)
	if err != nil {
		return Result{}, err
	}
	return Result{Outcome: "ok", Order: id}, s.stampExpiry(ctx, tx, id)
}

// limitExceeded is the naive limit's first statement (P2a D9).
func (s *Store) limitExceeded(ctx context.Context, tx pgx.Tx, a Attempt) (bool, error) {
	if s.Limit != "naive" {
		return false, nil
	}
	var limit *int64
	var held int64
	err := tx.QueryRow(ctx, sqlCount, a.Buyer, a.SKU).Scan(&limit, &held)
	return limit != nil && held+int64(a.Qty) > *limit, err
}

// Confirm moves a pending order to confirmed in one transaction and reports whether it changed.
func (s *Store) Confirm(ctx context.Context, order uint64, paymentID string) (bool, error) {
	var changed bool
	err := s.inTx(ctx, func(tx pgx.Tx) (err error) {
		changed, err = confirmPendingTx(ctx, tx, order, paymentID)
		return err
	})
	return changed && err == nil, err
}

func confirmPendingTx(ctx context.Context, tx pgx.Tx, order uint64, paymentID string) (bool, error) {
	result, err := tx.Exec(ctx, sqlConfirm, order, paymentID)
	return result.RowsAffected() > 0, err
}

// Cancel marks a pending order cancelled and restores its qty with the strategy's own write, in
// one transaction; a no-op when not pending. An optimistic conflict rolls both back and returns an
// error, so a retry redoes the whole compensation.
func (s *Store) Cancel(ctx context.Context, order uint64, reason string) error {
	return s.inTx(ctx, func(tx pgx.Tx) error {
		var sku string
		var qty int64
		query, args := sqlCancel, []any{order}
		if s.expiryWindow != nil {
			query, args = sqlCancelWithReason, append(args, reason)
		}
		err := tx.QueryRow(ctx, query, args...).Scan(&sku, &qty)
		if errors.Is(err, pgx.ErrNoRows) {
			return nil
		}
		if err != nil {
			return err
		}
		if s.Strategy.Kind == "conditional_update" { // no read, no app time
			_, err := tx.Exec(ctx, sqlGive, sku, qty)
			return err
		}
		v, version, _, err := s.read(ctx, tx, sku)
		if err != nil {
			return err
		}
		if err := s.appTime(ctx); err != nil {
			return err
		}
		_, err = s.write(ctx, tx, sku, v+qty, version)
		return err
	})
}

// inTx runs fn in one transaction at s.Iso on a newly acquired connection: commit when fn returns
// nil, else roll back.
func (s *Store) inTx(ctx context.Context, fn func(pgx.Tx) error) error {
	start := time.Now()
	conn, err := s.Pool.Acquire(ctx)
	if err != nil {
		return err
	}
	defer conn.Release()
	if s.OnAcquire != nil {
		s.OnAcquire(time.Since(start))
	}
	return pgx.BeginTxFunc(ctx, conn, pgx.TxOptions{IsoLevel: s.Iso}, fn)
}

// read is the strategy's stock read; select_for_update locks the row.
func (s *Store) read(ctx context.Context, tx pgx.Tx, sku string) (stock, version int64, at time.Time, err error) {
	q := sqlRead
	if s.Strategy.Kind == "select_for_update" {
		q = sqlReadLocked
	}
	err = tx.QueryRow(ctx, q, sku).Scan(&stock, &version, &at)
	return stock, version, at, err
}

// write stores a literal stock value; optimistic writes only over an unchanged version, else errConflict.
func (s *Store) write(ctx context.Context, tx pgx.Tx, sku string, stock, version int64) (at time.Time, err error) {
	if s.Strategy.Kind != "optimistic" {
		err = tx.QueryRow(ctx, sqlWrite, sku, stock).Scan(&at)
		return at, err
	}
	err = tx.QueryRow(ctx, sqlWriteVersioned, sku, stock, version).Scan(&at)
	if errors.Is(err, pgx.ErrNoRows) {
		return at, errConflict
	}
	return at, err
}

// appTime spends one app_time sample inside the transaction, cut short by the deadline.
func (s *Store) appTime(ctx context.Context) error {
	if s.waitAppTime != nil {
		return s.waitAppTime(ctx)
	}
	if s.AppTime == nil {
		return nil
	}
	select {
	case <-time.After(s.AppTime()):
		return nil
	case <-ctx.Done():
		return ctx.Err()
	}
}
