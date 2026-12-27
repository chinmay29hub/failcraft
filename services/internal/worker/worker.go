package worker

import (
	"context"
	"encoding/json"
	"errors"
	"hash/fnv"
	"log/slog"
	"math"
	"math/rand/v2"
	"net/http"
	"sync"
	"sync/atomic"
	"time"

	"github.com/jackc/pgx/v5/pgxpool"

	"github.com/chinmay29hub/failcraft/services/internal/mq"
	"github.com/chinmay29hub/failcraft/services/internal/svc"
	"github.com/chinmay29hub/failcraft/services/internal/vstock"
)

type Worker struct {
	ctx       context.Context
	cfg       Config
	policy    policy
	db        *pgxpool.Pool
	kv        *vstock.Client
	pay       *paymentClient
	broker    json.RawMessage
	amqpURL   string
	admin     mq.Bus
	metrics   *svc.Metrics
	inflight  atomic.Int64
	mu        sync.Mutex
	cancel    context.CancelFunc
	done      chan struct{}
	closed    bool
	seed      uint64
	windowMS  uint64
	crashStep func(*rand.Rand, mq.Delivery) int
}

func podReplica(pod string) uint32 {
	h := fnv.New32a()
	_, _ = h.Write([]byte(pod))
	return h.Sum32()
}

func New(ctx context.Context, cfg Config, getenv func(string) string) (*Worker, error) {
	p, err := parsePolicy(cfg)
	if err != nil {
		return nil, err
	}
	if err := mq.Validate(cfg.Queue.Broker); err != nil {
		return nil, err
	}
	if pod := getenv("FAILCRAFT_POD_NAME"); pod != "" { // Kubernetes pods are not numbered: the pod name seeds the stream
		cfg.Replica = podReplica(pod)
	}
	dsn, amqpURL := getenv("FAILCRAFT_DSN"), getenv("FAILCRAFT_AMQP")
	if dsn == "" || amqpURL == "" {
		return nil, errors.New("FAILCRAFT_DSN and FAILCRAFT_AMQP are required")
	}
	dbCfg, err := pgxpool.ParseConfig(dsn)
	if err != nil {
		return nil, errors.New("invalid worker database configuration")
	}
	dbCfg.MaxConns = int32(p.PoolSize) //nolint:gosec // parsePolicy caps pool_size at 65535
	db, err := pgxpool.NewWithConfig(ctx, dbCfg)
	if err != nil {
		return nil, errors.New("open worker database pool")
	}
	w := &Worker{
		ctx: ctx, cfg: cfg, policy: p, db: db, broker: cfg.Queue.Broker, amqpURL: amqpURL, metrics: svc.NewMetrics(),
	}
	w.crashStep = func(rng *rand.Rand, _ mq.Delivery) int {
		if p.CrashProb > 0 && rng.Float64() < p.CrashProb {
			return 1 + rng.IntN(4)
		}
		return 0
	}
	if cfg.Stock != nil && cfg.Stock.Kind == "cache_kv" {
		addr := getenv("FAILCRAFT_VALKEY")
		if addr == "" {
			w.Close()
			return nil, errors.New("FAILCRAFT_VALKEY is required for KV worker stock")
		}
		w.kv, err = vstock.New(addr, getenv("FAILCRAFT_VALKEY_PASSWORD"))
		if err != nil {
			w.Close()
			return nil, errors.New("connect worker to Valkey")
		}
	}
	if cfg.Payment != nil {
		w.pay, err = newPaymentClient(getenv("FAILCRAFT_PAY_URL"), cfg.Payment.TimeoutMS)
		if err != nil {
			w.Close()
			return nil, err
		}
	}
	w.admin, err = w.connect(ctx)
	if err != nil {
		w.Close()
		return nil, err
	}
	if getenv("FAILCRAFT_POD_NAME") != "" { // a pod the autoscaler adds or a restart replaces mid-run consumes at once; the run's reset and start still apply
		w.mu.Lock()
		w.begin()
		w.mu.Unlock()
	}
	return w, nil
}

func (w *Worker) connect(parent context.Context) (mq.Bus, error) {
	ctx, cancel := context.WithTimeout(parent, 1500*time.Millisecond)
	defer cancel()
	client, err := mq.Open(ctx, w.amqpURL, w.broker)
	if err != nil {
		return nil, errors.New("connect worker to message broker")
	}
	stop := context.AfterFunc(ctx, func() { _ = client.CloseDeadline(time.Now().Add(200 * time.Millisecond)) })
	defer stop()
	if err := client.Declare(w.cfg.Queue.Name); err != nil {
		_ = client.Close()
		return nil, err
	}
	return client, nil
}

func (w *Worker) Handler() http.Handler {
	mux := http.NewServeMux()
	svc.MountAdmin(mux, w.metrics, w.db.Ping)
	mux.HandleFunc("GET /admin/state", func(rw http.ResponseWriter, _ *http.Request) {
		pending, err := w.Pending()
		if err != nil {
			svc.WriteJSON(rw, http.StatusServiceUnavailable, map[string]string{"error": "worker queue unavailable"})
			return
		}
		svc.WriteJSON(rw, http.StatusOK, map[string]int64{"pending": pending})
	})
	mux.HandleFunc("POST /admin/start", w.start)
	mux.HandleFunc("POST /admin/reset", w.reset)
	return mux
}

func (w *Worker) Pending() (int64, error) {
	w.mu.Lock()
	defer w.mu.Unlock()
	if w.closed {
		return 0, errors.New("worker is closed")
	}
	ready, err := w.admin.Ready(w.cfg.Queue.Name)
	return int64(ready) + w.inflight.Load(), err
}

func (w *Worker) start(rw http.ResponseWriter, _ *http.Request) {
	w.mu.Lock()
	defer w.mu.Unlock()
	if w.closed {
		rw.WriteHeader(http.StatusServiceUnavailable)
		return
	}
	w.begin()
	rw.WriteHeader(http.StatusNoContent)
}

// begin starts the consumers unless they run. The caller holds w.mu.
func (w *Worker) begin() {
	if w.done == nil {
		ctx, cancel := context.WithCancel(w.ctx)
		w.cancel, w.done = cancel, make(chan struct{})
		go w.run(ctx, w.done)
	}
}

func (w *Worker) reset(rw http.ResponseWriter, req *http.Request) {
	var args struct {
		Seed            uint64 `json:"seed"`
		PaymentWindowMS uint64 `json:"payment_window_ms"`
	}
	if err := svc.DecodeJSON(rw, req, &args); err != nil {
		svc.WriteJSON(rw, http.StatusBadRequest, map[string]string{"error": "invalid worker reset"})
		return
	}
	w.mu.Lock()
	defer w.mu.Unlock()
	if w.closed {
		rw.WriteHeader(http.StatusServiceUnavailable)
		return
	}
	w.stop()
	if _, err := w.admin.Purge(w.cfg.Queue.Name); err != nil {
		_ = w.admin.Close()
		admin, err := w.connect(req.Context())
		if err != nil {
			rw.WriteHeader(http.StatusServiceUnavailable)
			return
		}
		w.admin = admin
		if _, err := w.admin.Purge(w.cfg.Queue.Name); err != nil {
			rw.WriteHeader(http.StatusServiceUnavailable)
			return
		}
	}
	w.seed, w.windowMS = args.Seed, args.PaymentWindowMS
	w.metrics.Reset()
	rw.WriteHeader(http.StatusNoContent)
}

func (w *Worker) Close() {
	w.mu.Lock()
	defer w.mu.Unlock()
	if w.closed {
		return
	}
	w.closed = true
	w.stop()
	if w.admin != nil {
		_ = w.admin.Close()
	}
	if w.kv != nil {
		w.kv.Close()
	}
	w.db.Close()
}

func (w *Worker) stop() {
	if w.done != nil {
		w.cancel()
		<-w.done
		w.done, w.cancel = nil, nil
	}
}

func (w *Worker) run(ctx context.Context, done chan struct{}) {
	defer close(done)
	var consumers sync.WaitGroup
	for i := range w.policy.Concurrency {
		consumers.Go(func() { w.consume(ctx, i) })
	}
	consumers.Wait()
}

func (w *Worker) consume(ctx context.Context, i uint32) {
	stream := uint64(w.cfg.Replica)<<32 | uint64(i)
	rng := rand.New(rand.NewPCG(w.seed, stream)) //nolint:gosec // repeatable simulation input
	for ctx.Err() == nil {
		client, err := w.connect(ctx)
		if err == nil {
			stop := context.AfterFunc(ctx, func() { _ = client.CloseDeadline(time.Now().Add(200 * time.Millisecond)) })
			err = client.ConsumeTracked(ctx, w.cfg.Queue.Name, &w.inflight, func(jobCtx context.Context, d mq.Delivery) mq.Ack {
				return w.handle(jobCtx, d, rng)
			})
			stop()
			_ = client.CloseDeadline(time.Now().Add(200 * time.Millisecond))
		}
		if ctx.Err() != nil {
			return
		}
		delay := max(100*time.Millisecond, time.Duration(w.policy.RestartMS)*time.Millisecond)
		if errors.Is(err, mq.ErrConsumerRestart) {
			delay = time.Duration(w.policy.RestartMS) * time.Millisecond
		} else if err != nil {
			slog.Warn("worker reconnecting", "error", err)
		}
		if !wait(ctx, delay) {
			return
		}
	}
}

func (w *Worker) handle(ctx context.Context, d mq.Delivery, rng *rand.Rand) mq.Ack {
	start := time.Now()
	if w.policy.PoisonProb > 0 && rng.Float64() < w.policy.PoisonProb {
		if d.Count == 0 {
			w.record("poison")
		}
		return mq.NackRequeue
	}
	stage := w.crashStep(rng, d)
	if stage == 1 {
		return w.crash()
	}
	if !wait(ctx, w.policy.ProcessTime.Sample(rng)) {
		return mq.CloseUnacked
	}
	if stage == 2 {
		return w.crash()
	}
	outcome, err := w.execute(ctx, d.Message, rng, stage)
	if errors.Is(err, errCrash) {
		return w.crash()
	}
	if ctx.Err() != nil {
		return mq.CloseUnacked
	}
	if err != nil {
		w.record("failed")
		return mq.NackRequeue
	}
	if stage == 4 {
		return w.crash()
	}
	w.record(outcome)
	w.metrics.Observe(svc.MetricID("latency_ns", "box", w.cfg.BoxID), time.Since(start).Nanoseconds())
	return mq.AckOK
}

func (w *Worker) crash() mq.Ack {
	w.metrics.Inc(svc.MetricID("crashes_total", "box", w.cfg.BoxID), 1)
	return mq.CloseUnacked
}

func (w *Worker) record(outcome string) {
	w.metrics.Inc(svc.MetricID("requests_total", "box", w.cfg.BoxID, "outcome", outcome), 1)
}

func wait(ctx context.Context, delay time.Duration) bool {
	if delay <= 0 {
		return ctx.Err() == nil
	}
	timer := time.NewTimer(delay)
	defer timer.Stop()
	select {
	case <-timer.C:
		return true
	case <-ctx.Done():
		return false
	}
}

func retryDelay(p retryPolicy, attempt uint32, previous time.Duration, rng *rand.Rand) time.Duration {
	b := p.Backoff
	switch b.Kind {
	case "fixed":
		return time.Duration(b.MS) * time.Millisecond
	case "exponential", "full_jitter":
		ms := math.Min(float64(b.CapMS), math.Ldexp(float64(b.BaseMS), int(min(attempt-1, 32))))
		if b.Kind == "full_jitter" {
			ms *= rng.Float64()
		}
		return time.Duration(ms * float64(time.Millisecond))
	case "decorrelated_jitter":
		base := time.Duration(b.BaseMS) * time.Millisecond
		high := max(base, 3*max(previous, base))
		return min(time.Duration(b.CapMS)*time.Millisecond, base+time.Duration(rng.Float64()*float64(high-base)))
	default:
		return 0
	}
}
