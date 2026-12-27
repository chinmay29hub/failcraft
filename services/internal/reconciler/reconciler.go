package reconciler

import (
	"context"
	"errors"
	"log/slog"
	"net/http"
	"sync"
	"time"

	"github.com/jackc/pgx/v5/pgxpool"

	"github.com/chinmay29hub/failcraft/services/internal/stock"
	"github.com/chinmay29hub/failcraft/services/internal/svc"
	"github.com/chinmay29hub/failcraft/services/internal/vstock"
)

type Reconciler struct {
	ctx      context.Context
	db       *pgxpool.Pool
	kv       *vstock.Client
	pay      *provider
	policy   policy
	strategy string
	metrics  *svc.Metrics
	box      string
	mu       sync.Mutex
	cancel   context.CancelFunc
	done     chan struct{}
	closed   bool
}

func New(ctx context.Context, cfg Config, getenv func(string) string) (*Reconciler, error) {
	p, err := parseConfig(cfg)
	if err != nil {
		return nil, err
	}
	r := &Reconciler{ctx: ctx, box: cfg.BoxID, policy: p, strategy: cfg.Orders.Strategy, metrics: svc.NewMetrics()}
	if p.RepairPayments {
		r.pay, err = newProvider(getenv("FAILCRAFT_PAY_URL"), cfg.Payment.TimeoutMS)
		if err != nil {
			return nil, err
		}
	}
	dsn := getenv("FAILCRAFT_DSN")
	if dsn == "" {
		return nil, errors.New("FAILCRAFT_DSN is required")
	}
	r.db, err = pgxpool.New(ctx, dsn)
	if err != nil {
		return nil, errors.New("invalid reconciler database configuration")
	}
	if cfg.Stock != nil {
		r.strategy = cfg.Stock.Strategy
		if cfg.Stock.Kind == "cache_kv" {
			addr := getenv("FAILCRAFT_VALKEY")
			if addr == "" {
				r.db.Close()
				return nil, errors.New("FAILCRAFT_VALKEY is required for KV reconciliation")
			}
			r.kv, err = vstock.New(addr, getenv("FAILCRAFT_VALKEY_PASSWORD"))
			if err != nil {
				r.db.Close()
				return nil, errors.New("connect reconciler to Valkey")
			}
		}
	}
	r.initMetrics()
	return r, nil
}

func (r *Reconciler) Handler() http.Handler {
	mux := http.NewServeMux()
	svc.MountAdmin(mux, r.metrics, r.db.Ping)
	mux.HandleFunc("GET /admin/state", func(w http.ResponseWriter, _ *http.Request) {
		svc.WriteJSON(w, http.StatusOK, map[string]int{"pending": r.Pending()})
	})
	mux.HandleFunc("POST /admin/start", r.start)
	mux.HandleFunc("POST /admin/reset", r.reset)
	return mux
}

func (r *Reconciler) Pending() int { return 0 }

func (r *Reconciler) start(w http.ResponseWriter, _ *http.Request) {
	r.mu.Lock()
	defer r.mu.Unlock()
	if r.closed {
		w.WriteHeader(http.StatusServiceUnavailable)
		return
	}
	if r.done == nil {
		ctx, cancel := context.WithCancel(r.ctx)
		r.cancel, r.done = cancel, make(chan struct{})
		go r.run(ctx, r.done)
	}
	w.WriteHeader(http.StatusNoContent)
}

func (r *Reconciler) reset(w http.ResponseWriter, req *http.Request) {
	var body struct {
		Seed            uint64 `json:"seed"`
		PaymentWindowMS uint32 `json:"payment_window_ms"`
	}
	if err := svc.DecodeJSON(w, req, &body); err != nil {
		svc.WriteJSON(w, http.StatusBadRequest, map[string]string{"error": "invalid reconciler reset"})
		return
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	if r.closed {
		w.WriteHeader(http.StatusServiceUnavailable)
		return
	}
	r.stop()
	r.metrics.Reset()
	r.initMetrics()
	w.WriteHeader(http.StatusNoContent)
}

func (r *Reconciler) Close() {
	r.mu.Lock()
	defer r.mu.Unlock()
	if !r.closed {
		r.closed = true
		r.stop()
		if r.kv != nil {
			r.kv.Close()
		}
		r.db.Close()
	}
}

func (r *Reconciler) stop() {
	if r.done != nil {
		r.cancel()
		<-r.done
		r.done, r.cancel = nil, nil
	}
}

func (r *Reconciler) initMetrics() {
	for _, kind := range []string{"stock", "confirm", "cancel", "refund"} {
		r.metrics.Inc(r.counter(kind), 0)
	}
}

func (r *Reconciler) counter(kind string) string {
	return svc.MetricID("reconciled_total", "box", r.box, "kind", kind)
}

func (r *Reconciler) run(ctx context.Context, done chan struct{}) {
	defer close(done)
	interval := time.Duration(r.policy.IntervalMS) * time.Millisecond
	timer := time.NewTimer(interval)
	defer timer.Stop()
	hadError := false
	for {
		select {
		case <-ctx.Done():
			return
		case <-timer.C:
		}
		err := r.tick(ctx)
		if err != nil && ctx.Err() == nil && !hadError {
			slog.Warn("reconciler will retry", "error", err)
		}
		hadError = err != nil
		timer.Reset(interval)
	}
}

func (r *Reconciler) tick(ctx context.Context) error {
	var err error
	if r.policy.RepairStock {
		err = r.repairStock(ctx)
	}
	if r.policy.RepairPayments {
		err = errors.Join(err, r.repairPayments(ctx))
		if r.kv != nil {
			err = errors.Join(err, stock.RestoreCancelledKV(ctx, r.db, r.kv, "reconciler", 100))
		}
	}
	return err
}
