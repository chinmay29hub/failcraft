package expiry

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"log/slog"
	"net/http"
	"sync"
	"time"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"

	"github.com/chinmay29hub/failcraft/services/internal/stock"
	"github.com/chinmay29hub/failcraft/services/internal/svc"
	"github.com/chinmay29hub/failcraft/services/internal/vstock"
)

type Config struct {
	BoxID  string          `json:"box_id"`
	Expiry json.RawMessage `json:"expiry"`
	Orders StoreLink       `json:"orders"`
	Stock  StockLink       `json:"stock"`
}

type StoreLink struct {
	BoxID    string `json:"box_id"`
	Strategy string `json:"strategy"`
}

type StockLink struct {
	BoxID    string `json:"box_id"`
	Kind     string `json:"kind"`
	Strategy string `json:"strategy"`
}

type Expiry struct {
	ctx      context.Context
	db       *pgxpool.Pool
	kv       *vstock.Client
	stock    StockLink
	interval time.Duration
	batch    uint32
	metrics  *svc.Metrics
	expired  string

	mu     sync.Mutex
	cancel context.CancelFunc
	done   chan struct{}
	closed bool
}

func New(ctx context.Context, cfg Config, getenv func(string) string) (*Expiry, error) {
	var policy struct {
		IntervalMS uint32 `json:"interval_ms"`
		Batch      uint32 `json:"batch"`
	}
	if err := json.Unmarshal(cfg.Expiry, &policy); err != nil {
		return nil, fmt.Errorf("decode expiry policy: %w", err)
	}
	if cfg.BoxID == "" || cfg.Orders.BoxID == "" || cfg.Stock.BoxID == "" || policy.IntervalMS == 0 || policy.Batch == 0 {
		return nil, errors.New("expiry requires a box ID, order and stock links, and positive interval and batch")
	}
	switch cfg.Stock.Kind {
	case "cache_kv":
	case "postgres":
		if cfg.Orders.BoxID != cfg.Stock.BoxID {
			return nil, errors.New("expiry requires SQL orders and stock in the same database")
		}
	default:
		return nil, errors.New("expiry stock kind must be postgres or cache_kv")
	}
	dsn := getenv("FAILCRAFT_DSN")
	if dsn == "" {
		return nil, errors.New("FAILCRAFT_DSN is required")
	}
	db, err := pgxpool.New(ctx, dsn)
	if err != nil {
		return nil, errors.New("invalid expiry database configuration")
	}
	e := &Expiry{
		ctx: ctx, db: db, stock: cfg.Stock, interval: time.Duration(policy.IntervalMS) * time.Millisecond,
		batch: policy.Batch, metrics: svc.NewMetrics(), expired: svc.MetricID("expired_total", "box", cfg.BoxID),
	}
	if cfg.Stock.Kind == "cache_kv" {
		addr := getenv("FAILCRAFT_VALKEY")
		if addr == "" {
			db.Close()
			return nil, errors.New("FAILCRAFT_VALKEY is required for KV expiry")
		}
		e.kv, err = vstock.New(addr, getenv("FAILCRAFT_VALKEY_PASSWORD"))
		if err != nil {
			db.Close()
			return nil, fmt.Errorf("open expiry stock client: %w", err)
		}
	}
	e.metrics.Inc(e.expired, 0)
	return e, nil
}

func (e *Expiry) Handler() http.Handler {
	mux := http.NewServeMux()
	svc.MountAdmin(mux, e.metrics, e.db.Ping)
	mux.HandleFunc("GET /admin/state", func(w http.ResponseWriter, _ *http.Request) {
		svc.WriteJSON(w, http.StatusOK, map[string]int{"pending": e.Pending()})
	})
	mux.HandleFunc("POST /admin/start", e.start)
	mux.HandleFunc("POST /admin/reset", e.reset)
	return mux
}

func (e *Expiry) Pending() int { return 0 }

func (e *Expiry) start(w http.ResponseWriter, _ *http.Request) {
	e.mu.Lock()
	defer e.mu.Unlock()
	if e.closed {
		w.WriteHeader(http.StatusServiceUnavailable)
		return
	}
	if e.done == nil {
		ctx, cancel := context.WithCancel(e.ctx)
		e.cancel, e.done = cancel, make(chan struct{})
		go e.run(ctx, e.done)
	}
	w.WriteHeader(http.StatusNoContent)
}

func (e *Expiry) reset(w http.ResponseWriter, req *http.Request) {
	var body struct {
		Seed            uint64 `json:"seed"`
		PaymentWindowMS uint32 `json:"payment_window_ms"`
	}
	if err := svc.DecodeJSON(w, req, &body); err != nil {
		svc.WriteJSON(w, http.StatusBadRequest, map[string]string{"error": "invalid expiry reset"})
		return
	}
	e.mu.Lock()
	defer e.mu.Unlock()
	if e.closed {
		w.WriteHeader(http.StatusServiceUnavailable)
		return
	}
	e.stop()
	e.metrics.Reset()
	e.metrics.Inc(e.expired, 0)
	w.WriteHeader(http.StatusNoContent)
}

func (e *Expiry) Close() {
	e.mu.Lock()
	defer e.mu.Unlock()
	if !e.closed {
		e.closed = true
		e.stop()
		if e.kv != nil {
			e.kv.Close()
		}
		e.db.Close()
	}
}

func (e *Expiry) stop() {
	if e.done != nil {
		e.cancel()
		<-e.done
		e.done, e.cancel = nil, nil
	}
}

func (e *Expiry) run(ctx context.Context, done chan struct{}) {
	defer close(done)
	timer := time.NewTimer(e.interval)
	defer timer.Stop()
	hadError := false
	for {
		select {
		case <-ctx.Done():
			return
		case <-timer.C:
		}
		tickCtx, cancel := context.WithTimeout(ctx, 5*time.Second)
		err := e.tick(tickCtx)
		cancel()
		if err != nil && ctx.Err() == nil && !hadError {
			slog.Warn("reservation expiry will retry", "error", err)
		}
		hadError = err != nil
		timer.Reset(e.interval)
	}
}

func (e *Expiry) tick(ctx context.Context) error {
	var expired []uint64
	err := pgx.BeginFunc(ctx, e.db, func(tx pgx.Tx) error {
		rows, err := tx.Query(ctx, `WITH due AS (
	SELECT id FROM orders WHERE status = 'pending' AND expires_at <= clock_timestamp()
	ORDER BY id LIMIT $1 FOR UPDATE SKIP LOCKED
)
UPDATE orders SET status = 'cancelled', cancelled_at = clock_timestamp(), cancel_reason = 'expired'
FROM due WHERE orders.id = due.id AND orders.status = 'pending' RETURNING orders.id`, int64(e.batch))
		if err != nil {
			return err
		}
		expired, err = pgx.CollectRows(rows, pgx.RowTo[uint64])
		if err != nil || e.kv != nil {
			return err
		}
		for _, id := range expired {
			if err := stock.RestoreTx(ctx, tx, e.stock.Strategy, id); err != nil {
				return err
			}
		}
		return nil
	})
	if err != nil {
		return err
	}
	e.metrics.Inc(e.expired, uint64(len(expired)))
	if e.kv != nil {
		return stock.RestoreCancelledKV(ctx, e.db, e.kv, "expired", e.batch)
	}
	return nil
}
