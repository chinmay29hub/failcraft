package checkout

import (
	"context"
	"crypto/rand"
	"encoding/json"
	"errors"
	"strings"
	"time"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgconn"

	"github.com/chinmay29hub/failcraft/services/internal/mq"
	"github.com/chinmay29hub/failcraft/services/internal/stock"
	"github.com/chinmay29hub/failcraft/services/internal/svc"
)

// StockKV is the key-value stock store of a checkout: *vstock.Client (Valkey, Redis), *MemcachedStock or *DynamoStock.
type StockKV interface {
	Reserve(ctx context.Context, sku string, qty int64) (bool, error)
	ReleaseOnce(ctx context.Context, sku string, qty int64, operation string) error
	Get(ctx context.Context, sku string) (int64, error)
	Inflight() int64
	Close()
}

// KV keeps one Valkey claim while the order store or queue accepts responsibility for it.
type KV struct {
	*Store
	client  StockKV
	queue   *QueueLink
	outbox  bool
	timeout time.Duration
	deps    StockDeps
}

const (
	codeStockUnconfirmed = "stock_reserve_unconfirmed"
	codeOrderUnconfirmed = "order_commit_unconfirmed"
	codeQueueUnconfirmed = "queue_publish_unconfirmed"
	codeQueueRejected    = "queue_rejected"
)

func unconfirmedClaim(code string) bool {
	return code == codeStockUnconfirmed || code == codeOrderUnconfirmed || code == codeQueueUnconfirmed
}

func newKV(cfg Config, store *Store, deps StockDeps) (*KV, error) {
	if (cfg.Store.Kind != "cache_kv" && cfg.Store.Kind != "nosql") || deps.Valkey == nil || deps.Retry == nil || deps.Land == nil {
		return nil, errors.New("cache_kv checkout requires Valkey and checkout retry dependencies")
	}
	if cfg.Queue != nil && deps.Publish == nil {
		return nil, errors.New("direct checkout requires a queue publisher")
	}
	return &KV{Store: store, client: deps.Valkey, queue: cfg.Queue, outbox: cfg.outboxEnabled(),
		timeout: time.Duration(cfg.Checkout.DBTimeoutMS) * time.Millisecond, deps: deps}, nil
}

func (k *KV) Reserve(ctx context.Context, a Attempt) Result {
	if a.Qty == 0 {
		return Result{Outcome: "error", Code: "bad_request"}
	}
	if k.Limit == "naive" {
		checked := k.deps.Retry(ctx, func(c context.Context) Result {
			var exceeded bool
			err := k.inTx(c, func(tx pgx.Tx) (err error) {
				exceeded, err = k.limitExceeded(c, tx, a)
				return err
			})
			if exceeded {
				return reserveResult(Result{Outcome: "limit_exceeded"}, err)
			}
			return reserveResult(Result{}, err)
		})
		if checked.Outcome != "" {
			return checked
		}
	}
	if err := k.appTime(ctx); err != nil {
		return reserveResult(Result{}, err)
	}
	c, cancel := context.WithTimeout(ctx, k.timeout)
	reserved, err := k.client.Reserve(c, a.SKU, int64(a.Qty))
	cancel()
	if err != nil {
		// The Lua call may have changed stock before its reply was lost.
		return Result{Outcome: "error", Code: codeStockUnconfirmed}
	}
	if !reserved {
		k.count("sold_out")
		return Result{Outcome: "sold_out"}
	}
	k.count("reserved")
	if k.queue != nil {
		return k.publish(ctx, a)
	}
	return k.createOrder(ctx, a)
}

func (k *KV) count(outcome string) {
	if k.deps.Inc != nil {
		k.deps.Inc(svc.MetricID("requests_total", "box", k.deps.StoreBox, "outcome", outcome), 1)
	}
}

func orderMessage(kind string, a Attempt, order uint64) mq.Message {
	return mq.Message{Type: kind, Order: order, Key: a.Key, Buyer: a.Buyer, SKU: a.SKU, Qty: a.Qty, Req: a.Req, Attempt: a.Attempt}
}

func (k *KV) publish(ctx context.Context, a Attempt) Result {
	c, cancel := context.WithTimeout(ctx, k.timeout)
	defer cancel()
	err := k.deps.Publish(c, k.queue.Name, orderMessage("order_requested", a, 0))
	if err == nil {
		if k.deps.Inc != nil && k.queue.BoxID != "" {
			k.deps.Inc(svc.MetricID("published_total", "box", k.queue.BoxID), 1)
		}
		return Result{Outcome: "ok"}
	}
	if errors.Is(err, mq.ErrRejected) {
		return k.release(a, Result{Outcome: "error", Code: codeQueueRejected})
	}
	// Replaying or restoring a message without a confirm could give the worker two claims.
	return Result{Outcome: "error", Code: codeQueueUnconfirmed}
}

const sqlKVInsert = `INSERT INTO orders (id, req, attempt, buyer, sku, qty, key, slot, status, confirmed_at)
	VALUES ($1, $2, $3, $4, $5, $6, $7, CASE WHEN $8::boolean THEN 1 END,
	CASE WHEN $9::boolean THEN 'confirmed' ELSE 'pending' END,
	CASE WHEN $9::boolean THEN clock_timestamp() END) ON CONFLICT (id) DO NOTHING`

func (k *KV) createOrder(ctx context.Context, a Attempt) Result {
	var order uint64
	var unconfirmed bool
	result := k.deps.Retry(ctx, func(c context.Context) Result {
		readyToCommit := false
		err := k.inTx(c, func(tx pgx.Tx) error {
			if order == 0 {
				if err := tx.QueryRow(c, `SELECT nextval(pg_get_serial_sequence('orders', 'id'))`).Scan(&order); err != nil {
					return err
				}
			}
			if err := k.insertOrder(c, tx, order, a); err != nil {
				return err
			}
			readyToCommit = true
			return nil
		})
		if readyToCommit && err != nil && !knownCommitFailure(err) {
			unconfirmed = true
			return Result{Outcome: "error", Code: "timeout"}
		}
		return reserveResult(Result{Outcome: "ok", Order: order}, err)
	})
	if result.Outcome == "ok" {
		return result
	}
	if unconfirmed {
		return Result{Outcome: "error", Code: codeOrderUnconfirmed}
	}
	return k.release(a, result)
}

func knownCommitFailure(err error) bool {
	var pgErr *pgconn.PgError
	return errors.Is(err, pgx.ErrTxCommitRollback) ||
		(errors.As(err, &pgErr) && (pgErr.Code == "40001" || pgErr.Code == "40P01" || strings.HasPrefix(pgErr.Code, "23")))
}

func (k *KV) insertOrder(ctx context.Context, tx pgx.Tx, id uint64, a Attempt) error {
	inserted, err := tx.Exec(ctx, sqlKVInsert, id, a.Req, a.Attempt, a.Buyer, a.SKU, a.Qty, a.Key,
		k.Limit == "unique_constraint", k.Direct && !k.outbox)
	if err != nil || inserted.RowsAffected() == 0 {
		return err
	}
	if err := k.stampExpiry(ctx, tx, id); err != nil {
		return err
	}
	if k.outbox {
		payload, err := json.Marshal(orderMessage("order_created", a, id))
		if err != nil {
			return err
		}
		_, err = tx.Exec(ctx, `INSERT INTO outbox (order_id, payload) VALUES ($1, $2::jsonb)`, id, payload)
		return err
	}
	return nil
}

func (k *KV) release(a Attempt, result Result) Result {
	operation := "checkout:" + rand.Text()
	if err := k.deps.Land(func(c context.Context) error {
		return k.client.ReleaseOnce(c, a.SKU, int64(a.Qty), operation)
	}); err != nil {
		return Result{Outcome: "error", Code: "shutdown"}
	}
	return result
}

// Cancel commits the SQL status before restoring Valkey. The shared marker makes a retry safe
// across a lost release reply and gives reconciliation a durable record of unfinished work.
func (k *KV) Cancel(ctx context.Context, order uint64, reason string) error {
	if reason == "" {
		reason = "restore"
	}
	if err := k.inTx(ctx, func(tx pgx.Tx) error {
		_, err := tx.Exec(ctx, sqlCancelWithReason, order, reason)
		return err
	}); err != nil {
		return err
	}
	for {
		var storedReason string
		err := k.Pool.QueryRow(ctx, `SELECT cancel_reason FROM orders
			WHERE id = $1 AND status = 'cancelled' AND cancel_reason IS NOT NULL AND stock_restored_at IS NULL`, order).Scan(&storedReason)
		if errors.Is(err, pgx.ErrNoRows) {
			return nil
		}
		if err != nil {
			return err
		}
		if err := stock.RestoreCancelledKV(ctx, k.Pool, k.client, storedReason, 32); err != nil {
			return err
		}
	}
}
