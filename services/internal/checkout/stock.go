package checkout

import (
	"context"
	"database/sql"
	"database/sql/driver"
	"errors"
	"fmt"
	"math"
	"math/rand/v2"
	"time"

	mysqldrv "github.com/go-sql-driver/mysql"
	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"

	"github.com/chinmay29hub/failcraft/services/internal/mq"
	"github.com/chinmay29hub/failcraft/services/internal/stock"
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
	Valkey          StockKV // the stock client of a cache_kv or nosql store: Valkey, Redis, Memcached or DynamoDB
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
	if cfg.Store.Kind == "cache_kv" || cfg.Store.Kind == "nosql" {
		return newKV(cfg, store, deps)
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

// NewMySQLStock is NewStock for the mysql dialect (validate admits only the four SQL strategies).
func NewMySQLStock(cfg Config, db *sql.DB, deps StockDeps) (Stock, error) {
	strategy, err := ParseStrategy(cfg.Store.Strategy)
	if err != nil {
		return nil, err
	}
	iso, err := ParseSQLIsolation(cfg.orderIsolation())
	if err != nil {
		return nil, err
	}
	store := NewMySQLStore(db, strategy, iso, cfg.Checkout.PerUserLimitCheck, cfg.Payment == nil, nil, deps.OnAcquire)
	store.waitAppTime = deps.AppTime
	if cfg.expiryEnabled() {
		store.expiryWindow = deps.PaymentWindowMS
		if store.expiryWindow == nil {
			store.expiryWindow = func() uint64 { return 0 }
		}
	}
	return store, nil
}

// openMySQL opens the order pool: poolSize connections, none kept warm beyond use.
// pinnedShare of the new connections pin themselves (see Config.PinnedShare).
func openMySQL(dsn string, poolSize int, pinnedShare float64) (*sql.DB, error) {
	conf, err := MySQLDSN(dsn)
	if err != nil {
		return nil, err
	}
	mc, err := mysqldrv.ParseDSN(conf)
	if err != nil {
		return nil, fmt.Errorf("pool: %w", err)
	}
	base, err := mysqldrv.NewConnector(mc)
	if err != nil {
		return nil, fmt.Errorf("pool: %w", err)
	}
	db := sql.OpenDB(pinningConnector{base, pinnedShare})
	db.SetMaxOpenConns(poolSize)
	db.SetMaxIdleConns(poolSize)
	return db, nil
}

// pinningConnector runs SET @failcraft_pin = 1 on a share of the connections it opens.
type pinningConnector struct {
	driver.Connector
	share float64
}

func (p pinningConnector) Connect(ctx context.Context) (driver.Conn, error) {
	c, err := p.Connector.Connect(ctx)
	if err != nil || p.share <= 0 || rand.Float64() >= p.share { //nolint:gosec // jitter for a fault injector, not security
		return c, err
	}
	if _, err := c.(driver.ExecerContext).ExecContext(ctx, "SET @failcraft_pin = 1", nil); err != nil {
		_ = c.Close()
		return nil, fmt.Errorf("pin connection: %w", err)
	}
	return c, nil
}
