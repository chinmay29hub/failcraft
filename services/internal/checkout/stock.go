package checkout

import (
	"context"
	"errors"
	"math"
	"time"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"

	"github.com/chinmay29hub/failcraft/services/internal/mq"
	"github.com/chinmay29hub/failcraft/services/internal/stock"
	"github.com/chinmay29hub/failcraft/services/internal/vstock"
)

// Stock runs one strategy's purchase and payment compensation programs.
type Stock interface {
	Reserve(ctx context.Context, a Attempt) Result
	Confirm(ctx context.Context, order uint64, paymentID string) (confirmed bool, err error)
	Cancel(ctx context.Context, order uint64, reason string) error
}

// StockDeps supplies the replica's app work, metrics and random draw to each strategy.
type StockDeps struct {
	AppTime         func(context.Context) error
	OnAcquire       func(time.Duration)
	Observe         func(id string, value int64)
	Inc             func(id string, n uint64)
	Rand            func() uint64
	StoreBox        string
	PaymentWindowMS func() uint64
	Valkey          *vstock.Client
	Publish         func(context.Context, string, mq.Message) error
	Retry           func(context.Context, func(context.Context) Result) Result
	Land            func(func(context.Context) error) error
}

// NewStock selects the implementation for the store configuration.
func NewStock(cfg Config, pool *pgxpool.Pool, deps StockDeps) (Stock, error) {
	strategy, err := ParseStrategy(cfg.Store.Strategy)
	if err != nil {
		return nil, err
	}
	iso, err := ParseIsolation(cfg.orderIsolation())
	if err != nil {
		return nil, err
	}
	store := &Store{Pool: pool, Strategy: strategy, Iso: iso, Limit: cfg.Checkout.PerUserLimitCheck,
		Direct: cfg.Payment == nil, OnAcquire: deps.OnAcquire, waitAppTime: deps.AppTime}
	if cfg.expiryEnabled() {
		store.expiryWindow = deps.PaymentWindowMS
		if store.expiryWindow == nil {
			store.expiryWindow = func() uint64 { return 0 }
		}
	}
	switch strategy.Kind {
	case "group_commit":
		return newGroupCommit(store, deps), nil
	case "bucketed":
		if deps.Rand == nil {
			return nil, errors.New("bucketed stock needs a replica random source")
		}
		return &Buckets{Store: store, rand: deps.Rand}, nil
	case "row_per_unit":
		return &Units{Store: store}, nil
	case "lua_reservation":
		return newKV(cfg, store, deps)
	default:
		return store, nil
	}
}

// stampExpiry keeps the expiry on the same committed write as the order. Infinity represents a
// reset window whose end is beyond Postgres's finite timestamp range.
func (s *Store) stampExpiry(ctx context.Context, tx pgx.Tx, orders ...uint64) error {
	if s.expiryWindow == nil {
		return nil
	}
	window := float64(s.expiryWindow())
	// Postgres stores the time part of an interval in signed microseconds. Check it
	// before passing the parameter because planning may evaluate the interval expression.
	if window >= float64(math.MaxInt64/(time.Millisecond/time.Microsecond)) {
		_, err := tx.Exec(ctx, `UPDATE orders SET expires_at = 'infinity' WHERE id = ANY($1::bigint[])`, orders)
		return err
	}
	_, err := tx.Exec(ctx, `WITH stamp AS MATERIALIZED (SELECT clock_timestamp() AS at)
		UPDATE orders SET expires_at = CASE
			WHEN $2::double precision >= 1000 *
				(extract(epoch FROM '294276-12-31 23:59:59.999999+00'::timestamptz) - extract(epoch FROM stamp.at))
			THEN 'infinity'::timestamptz
			ELSE stamp.at + $2::double precision * interval '1 millisecond'
		END FROM stamp WHERE id = ANY($1::bigint[])`, orders, window)
	return err
}

// cancelAndRestore atomically cancels a pending order and restores its layout's stock.
func (s *Store) cancelAndRestore(ctx context.Context, order uint64, reason string) error {
	return s.inTx(ctx, func(tx pgx.Tx) error {
		changed, err := tx.Exec(ctx, `UPDATE orders SET status = 'cancelled', cancelled_at = clock_timestamp(),
			cancel_reason = NULLIF($2, '') WHERE id = $1 AND status = 'pending'`, order, reason)
		if err != nil || changed.RowsAffected() == 0 {
			return err
		}
		return stock.RestoreTx(ctx, tx, s.Strategy.Kind, order)
	})
}
