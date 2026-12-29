package checkout

import (
	"context"
	"database/sql"
	"errors"
	"time"
)

// MySQLStore is Store on database/sql with MySQL's dialect (D8): no RETURNING, so the stock and the
// database clock are read back in the same transaction, and SYSDATE(6) is the execution-time clock
// (NOW() would be the statement start). TiDB and Vitess speak the same wire and reuse it.
// It runs naive_rmw, select_for_update, conditional_update and optimistic.
type MySQLStore struct {
	DB        *sql.DB
	Strategy  Strategy
	Iso       sql.IsolationLevel
	Limit     string // none | naive | unique_constraint
	Direct    bool   // no payment link: insert the order as confirmed
	AppTime   func() time.Duration
	OnAcquire func(wait time.Duration)

	waitAppTime  func(context.Context) error
	expiryWindow func() uint64
}

// NewMySQLStore builds a store over db; the server's stock factory sets the app-time and expiry hooks.
func NewMySQLStore(db *sql.DB, strategy Strategy, iso sql.IsolationLevel, limit string, direct bool, appTime func() time.Duration, onAcquire func(time.Duration)) *MySQLStore {
	return &MySQLStore{DB: db, Strategy: strategy, Iso: iso, Limit: limit, Direct: direct, AppTime: appTime, OnAcquire: onAcquire}
}

const (
	myCount = `SELECT (SELECT per_user_limit FROM skus WHERE id = ?), COALESCE(SUM(qty), 0)
		FROM orders WHERE buyer = ? AND sku = ? AND status <> 'cancelled'`
	myRead       = `SELECT stock, version, SYSDATE(6) FROM skus WHERE id = ?`
	myReadLocked = `SELECT stock, version, SYSDATE(6) FROM skus WHERE id = ? FOR UPDATE`
	myWrite      = `UPDATE skus SET stock = ? WHERE id = ?`
	myWriteVer   = `UPDATE skus SET stock = ?, version = version + 1 WHERE id = ? AND version = ?`
	myTake       = `UPDATE skus SET stock = stock - ? WHERE id = ? AND stock >= ?`
	myStock      = `SELECT stock, SYSDATE(6) FROM skus WHERE id = ?`
	myNow        = `SELECT SYSDATE(6)`
	myGive       = `UPDATE skus SET stock = stock + ? WHERE id = ?`
	myInsert     = "INSERT INTO orders (req, attempt, buyer, sku, qty, `key`, slot, read_stock, wrote_stock, read_at, wrote_at, status, confirmed_at, created_at)" +
		" VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, IF(?, 'confirmed', 'pending'), IF(?, SYSDATE(6), NULL), SYSDATE(6))"
	myConfirm = `UPDATE orders SET status = 'confirmed', confirmed_at = SYSDATE(6), payment_id = ? WHERE id = ? AND status = 'pending'`
	myPending = `SELECT sku, qty FROM orders WHERE id = ? AND status = 'pending' FOR UPDATE`
	myCancel  = `UPDATE orders SET status = 'cancelled', cancelled_at = SYSDATE(6), cancel_reason = NULLIF(?, '') WHERE id = ?`
	myExpiry  = `UPDATE orders SET expires_at = DATE_ADD(SYSDATE(6), INTERVAL ? MICROSECOND) WHERE id = ?`
)

// Reserve runs one purchase transaction at s.Iso. Like Store it never returns a Go error.
func (s *MySQLStore) Reserve(ctx context.Context, a Attempt) Result {
	var res Result
	err := s.inTx(ctx, func(tx *sql.Tx) (err error) {
		res, err = s.reserve(ctx, tx, a)
		return err
	})
	return reserveResult(res, err)
}

func (s *MySQLStore) reserve(ctx context.Context, tx *sql.Tx, a Attempt) (Result, error) {
	qty := int64(a.Qty)
	if s.Limit == "naive" {
		var limit sql.NullInt64
		var held int64
		if err := tx.QueryRowContext(ctx, myCount, a.SKU, a.Buyer, a.SKU).Scan(&limit, &held); err != nil {
			return Result{}, err
		}
		if limit.Valid && held+qty > limit.Int64 {
			return Result{Outcome: "limit_exceeded"}, nil
		}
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
		res, err := tx.ExecContext(ctx, myTake, qty, a.SKU, qty)
		if err != nil {
			return Result{}, err
		}
		if n, err := res.RowsAffected(); err != nil || n == 0 {
			return Result{Outcome: "sold_out"}, err
		}
		// The row lock from the UPDATE is held, so this read is the value the UPDATE wrote.
		if err := tx.QueryRowContext(ctx, myStock, a.SKU).Scan(&wrote, &wroteAt); err != nil {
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
	if s.Limit == "unique_constraint" { // validation guarantees limit 1
		slot = new(int32(1))
	}
	res, err := tx.ExecContext(ctx, myInsert, a.Req, a.Attempt, a.Buyer, a.SKU, qty, a.Key, slot, read, wrote, readAt, wroteAt, s.Direct, s.Direct)
	if err != nil {
		return Result{}, err
	}
	id, err := res.LastInsertId()
	if err != nil {
		return Result{}, err
	}
	if s.expiryWindow != nil {
		window := time.Duration(min(s.expiryWindow(), 1<<40)) * time.Millisecond // ~35 years: the finite stand-in for "never"
		if _, err := tx.ExecContext(ctx, myExpiry, window.Microseconds(), id); err != nil {
			return Result{}, err
		}
	}
	return Result{Outcome: "ok", Order: uint64(id)}, nil //nolint:gosec // AUTO_INCREMENT ids are positive
}

// Confirm moves a pending order to confirmed and reports whether it changed.
func (s *MySQLStore) Confirm(ctx context.Context, order uint64, paymentID string) (bool, error) {
	var changed bool
	err := s.inTx(ctx, func(tx *sql.Tx) error {
		res, err := tx.ExecContext(ctx, myConfirm, paymentID, order)
		if err != nil {
			return err
		}
		n, err := res.RowsAffected()
		changed = n > 0
		return err
	})
	return changed && err == nil, err
}

// Cancel marks a pending order cancelled and restores its qty with the strategy's own write; a no-op when not pending.
func (s *MySQLStore) Cancel(ctx context.Context, order uint64, reason string) error {
	return s.inTx(ctx, func(tx *sql.Tx) error {
		var sku string
		var qty int64
		err := tx.QueryRowContext(ctx, myPending, order).Scan(&sku, &qty)
		if errors.Is(err, sql.ErrNoRows) {
			return nil
		}
		if err != nil {
			return err
		}
		if _, err := tx.ExecContext(ctx, myCancel, reason, order); err != nil {
			return err
		}
		if s.Strategy.Kind == "conditional_update" {
			_, err := tx.ExecContext(ctx, myGive, qty, sku)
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

func (s *MySQLStore) inTx(ctx context.Context, fn func(*sql.Tx) error) error {
	start := time.Now()
	conn, err := s.DB.Conn(ctx)
	if err != nil {
		return err
	}
	defer func() { _ = conn.Close() }()
	if s.OnAcquire != nil {
		s.OnAcquire(time.Since(start))
	}
	tx, err := conn.BeginTx(ctx, &sql.TxOptions{Isolation: s.Iso})
	if err != nil {
		return err
	}
	if err := fn(tx); err != nil {
		_ = tx.Rollback()
		return err
	}
	return tx.Commit()
}

func (s *MySQLStore) read(ctx context.Context, tx *sql.Tx, sku string) (stock, version int64, at time.Time, err error) {
	q := myRead
	if s.Strategy.Kind == "select_for_update" {
		q = myReadLocked
	}
	err = tx.QueryRowContext(ctx, q, sku).Scan(&stock, &version, &at)
	return stock, version, at, err
}

// write stores a literal stock value; optimistic writes only over an unchanged version, else errConflict.
func (s *MySQLStore) write(ctx context.Context, tx *sql.Tx, sku string, stock, version int64) (at time.Time, err error) {
	q, args := myWrite, []any{stock, sku}
	if s.Strategy.Kind == "optimistic" {
		q, args = myWriteVer, []any{stock, sku, version}
	}
	res, err := tx.ExecContext(ctx, q, args...)
	if err != nil {
		return at, err
	}
	if n, err := res.RowsAffected(); err != nil {
		return at, err
	} else if n == 0 && s.Strategy.Kind == "optimistic" {
		return at, errConflict
	}
	err = tx.QueryRowContext(ctx, myNow).Scan(&at)
	return at, err
}

func (s *MySQLStore) appTime(ctx context.Context) error {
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
