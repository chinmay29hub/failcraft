package outbox

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"log/slog"
	"math/rand/v2"
	"net/http"
	"sync"
	"time"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"

	"github.com/chinmay29hub/failcraft/services/internal/mq"
	"github.com/chinmay29hub/failcraft/services/internal/svc"
)

var errRestart = errors.New("simulated outbox relay crash")

type Relay struct {
	ctx            context.Context
	pool           *pgxpool.Pool
	queue          string
	broker         json.RawMessage
	amqpURL        string
	interval       time.Duration
	restart        time.Duration
	batch          uint32
	crashProb      float64
	metrics        *svc.Metrics
	published      string
	queuePublished string

	mu     sync.Mutex
	cancel context.CancelFunc
	done   chan struct{}
	closed bool
	client mq.Bus // owned by the poller while it runs, otherwise guarded by mu
	draw   func() float64
}

func New(ctx context.Context, cfg Config, getenv func(string) string) (*Relay, error) {
	polling, err := parsePolling(cfg.Relay)
	if err != nil {
		return nil, err
	}
	if cfg.BoxID == "" || cfg.Source.BoxID == "" || cfg.Queue.Name == "" {
		return nil, errors.New("relay requires a box ID, source box and queue name")
	}
	if err := mq.Validate(cfg.Queue.Broker); err != nil {
		return nil, err
	}
	dsn, amqpURL := getenv("FAILCRAFT_DSN"), getenv("FAILCRAFT_AMQP")
	if dsn == "" || amqpURL == "" {
		return nil, errors.New("FAILCRAFT_DSN and FAILCRAFT_AMQP are required")
	}
	pool, err := pgxpool.New(ctx, dsn)
	if err != nil {
		return nil, errors.New("invalid relay database configuration")
	}
	r := &Relay{
		ctx: ctx, pool: pool, queue: cfg.Queue.Name, broker: cfg.Queue.Broker, amqpURL: amqpURL,
		interval: time.Duration(polling.Mode.IntervalMS) * time.Millisecond,
		restart:  time.Duration(polling.RestartMS) * time.Millisecond,
		batch:    polling.Mode.Batch, crashProb: polling.CrashProb,
		metrics: svc.NewMetrics(), published: svc.MetricID("published_total", "box", cfg.BoxID),
	}
	if cfg.Queue.BoxID != "" {
		r.queuePublished = svc.MetricID("published_total", "box", cfg.Queue.BoxID)
	}
	r.seed(0)
	if err := r.connect(); err != nil {
		pool.Close()
		return nil, err
	}
	return r, nil
}

func (r *Relay) Handler() http.Handler {
	mux := http.NewServeMux()
	svc.MountAdmin(mux, r.metrics, r.pool.Ping)
	mux.HandleFunc("GET /admin/state", func(w http.ResponseWriter, req *http.Request) {
		count, err := r.Pending(req.Context())
		if err != nil {
			svc.WriteJSON(w, http.StatusServiceUnavailable, map[string]string{"error": "outbox unavailable"})
			return
		}
		svc.WriteJSON(w, http.StatusOK, map[string]int64{"pending": count})
	})
	mux.HandleFunc("POST /admin/start", r.start)
	mux.HandleFunc("POST /admin/reset", r.reset)
	return mux
}

func (r *Relay) start(w http.ResponseWriter, _ *http.Request) {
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

func (r *Relay) Pending(ctx context.Context) (int64, error) {
	var n int64
	err := r.pool.QueryRow(ctx, "SELECT count(*) FROM outbox WHERE sent_at IS NULL").Scan(&n)
	return n, err
}

func (r *Relay) Close() {
	r.mu.Lock()
	defer r.mu.Unlock()
	if r.closed {
		return
	}
	r.closed = true
	r.stop()
	r.disconnect()
	r.pool.Close()
}

func (r *Relay) reset(w http.ResponseWriter, req *http.Request) {
	var body struct {
		Seed            uint64 `json:"seed"`
		PaymentWindowMS uint32 `json:"payment_window_ms"`
	}
	if err := svc.DecodeJSON(w, req, &body); err != nil {
		svc.WriteJSON(w, http.StatusBadRequest, map[string]string{"error": "invalid relay reset"})
		return
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	if r.closed {
		w.WriteHeader(http.StatusServiceUnavailable)
		return
	}
	r.stop()
	if err := r.connect(); err != nil {
		svc.WriteJSON(w, http.StatusServiceUnavailable, map[string]string{"error": "relay could not connect to the queue"})
		return
	}
	if _, err := r.client.Purge(r.queue); err != nil {
		r.disconnect()
		svc.WriteJSON(w, http.StatusServiceUnavailable, map[string]string{"error": "relay could not purge the queue"})
		return
	}
	r.metrics.Reset()
	r.seed(body.Seed)
	w.WriteHeader(http.StatusNoContent)
}

func (r *Relay) seed(seed uint64) {
	rng := rand.New(rand.NewPCG(seed, 0)) //nolint:gosec // deterministic simulated crashes
	r.draw = rng.Float64
	r.metrics.Inc(r.published, 0)
}

func (r *Relay) stop() {
	if r.done != nil {
		r.cancel()
		<-r.done
		r.done, r.cancel = nil, nil
	}
}

func (r *Relay) connect() error {
	if r.client != nil {
		return nil
	}
	client, err := mq.Open(r.ctx, r.amqpURL, r.broker)
	if err != nil {
		return errors.New("connect relay to message broker")
	}
	if err := client.Declare(r.queue); err != nil {
		_ = client.Close()
		return fmt.Errorf("declare relay queue: %w", err)
	}
	r.client = client
	return nil
}

func (r *Relay) disconnect() {
	if r.client != nil {
		_ = r.client.Close()
		r.client = nil
	}
}

func (r *Relay) run(ctx context.Context, done chan struct{}) {
	defer close(done)
	timer := time.NewTimer(r.interval)
	defer timer.Stop()
	hadError := false
	for {
		select {
		case <-ctx.Done():
			return
		case <-timer.C:
		}
		tickCtx, cancel := context.WithTimeout(ctx, 5*time.Second)
		err := r.tick(tickCtx)
		cancel()
		delay := r.interval
		if errors.Is(err, errRestart) {
			r.disconnect()
			delay += r.restart
		} else if err != nil && ctx.Err() == nil && !hadError {
			slog.Warn("outbox relay will retry", "error", err)
		}
		hadError = err != nil && !errors.Is(err, errRestart)
		timer.Reset(delay)
	}
}

func (r *Relay) tick(ctx context.Context) error {
	if err := r.connect(); err != nil {
		return err
	}
	return pgx.BeginFunc(ctx, r.pool, func(tx pgx.Tx) error {
		rows, err := tx.Query(ctx, `SELECT id, payload FROM outbox WHERE sent_at IS NULL
ORDER BY id LIMIT $1 FOR UPDATE SKIP LOCKED`, int64(r.batch))
		if err != nil {
			return err
		}
		type item struct {
			id      int64
			payload []byte
		}
		items, err := pgx.CollectRows(rows, func(row pgx.CollectableRow) (item, error) {
			var entry item
			err := row.Scan(&entry.id, &entry.payload)
			return entry, err
		})
		if err != nil || len(items) == 0 {
			return err
		}
		ids := make([]int64, 0, len(items))
		for _, entry := range items {
			var message mq.Message
			if err := json.Unmarshal(entry.payload, &message); err != nil {
				return fmt.Errorf("decode outbox row %d: %w", entry.id, err)
			}
			if err := r.client.Publish(ctx, r.queue, message); err != nil {
				if !errors.Is(err, mq.ErrRejected) {
					r.disconnect()
				}
				return err
			}
			r.metrics.Inc(r.published, 1)
			if r.queuePublished != "" {
				r.metrics.Inc(r.queuePublished, 1)
			}
			ids = append(ids, entry.id)
		}
		if r.crashProb > 0 && r.draw() < r.crashProb {
			return errRestart
		}
		_, err = tx.Exec(ctx, "UPDATE outbox SET sent_at = clock_timestamp() WHERE id = ANY($1)", ids)
		return err
	})
}
