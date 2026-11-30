package checkout

import (
	"context"
	"fmt"
	"math/rand/v2"
	"net/http"
	"regexp"
	"strconv"
	"sync"
	"sync/atomic"
	"time"

	"github.com/exaring/otelpgx"
	"github.com/failsafe-go/failsafe-go"
	"github.com/failsafe-go/failsafe-go/retrypolicy"
	"github.com/jackc/pgx/v5/pgxpool"
	"go.opentelemetry.io/contrib/instrumentation/net/http/otelhttp"

	"github.com/chinmay29hub/failcraft/services/internal/svc"
)

var (
	keyRE  = regexp.MustCompile(`^[A-Za-z0-9._:-]{1,128}$`)
	seedRE = regexp.MustCompile(`^[0-9a-f]{16}$`)
)

// statusOf maps a checkout outcome onto its HTTP status.
var statusOf = map[string]int{
	"ok":             http.StatusOK,
	"sold_out":       http.StatusConflict,
	"limit_exceeded": http.StatusConflict,
	"payment_failed": http.StatusPaymentRequired,
	"pending":        http.StatusAccepted, // a business outcome: idempotency stores and replays it
	"error":          http.StatusServiceUnavailable,
}

// reply is the POST /checkout response body; idempotency stores and replays it.
type reply struct {
	Outcome string `json:"outcome"`
	OrderID uint64 `json:"order_id,omitempty"`
	Code    string `json:"code,omitempty"`
}

type checkoutReq struct {
	Buyer uint32 `json:"buyer"`
	SKU   string `json:"sku"`
	Qty   uint32 `json:"qty"`
}

// Server is one checkout replica: POST /checkout plus the admin endpoints.
type Server struct {
	cfg       Config
	life      context.Context // ends at shutdown; stops compensation retries
	dbTimeout time.Duration
	pool      *pgxpool.Pool
	store     *Store
	metrics   *svc.Metrics
	retry     failsafe.Executor[Result]
	pay       *http.Client  // nil without a payment link
	threads   chan struct{} // one token per busy thread; blocked senders queue FIFO

	qmu     sync.Mutex
	waiting int // requests queued for a thread

	inflight atomic.Int64 // checkout requests being handled: on a thread or queued for one, client gone or not

	bg background // status checks and delayed captures of the current run

	rmu sync.Mutex
	rng *rand.Rand // PCG(seed, ReplicaSeed): app_time and full_jitter draws
}

// NewServer opens a lazy pool (MaxConns pool_size, MinConns 0) on dsn; ctx bounds the server's life.
func NewServer(ctx context.Context, cfg Config, dsn string) (*Server, error) {
	if err := cfg.validate(); err != nil {
		return nil, err
	}
	seed, err := ReplicaSeed(cfg)
	if err != nil {
		return nil, err
	}
	strategy, _ := ParseStrategy(cfg.Store.Strategy) // validated
	iso, _ := ParseIsolation(cfg.Store.Isolation)    // validated
	pcfg, err := pgxpool.ParseConfig(dsn)
	if err != nil {
		return nil, fmt.Errorf("dsn: %w", err)
	}
	pcfg.MaxConns = int32(cfg.Checkout.PoolSize) //nolint:gosec // validate bounds pool_size to int32
	pcfg.MinConns = 0
	pcfg.ConnConfig.Tracer = otelpgx.NewTracer() // a no-op provider until svc.SetupOTel installs one
	pool, err := pgxpool.NewWithConfig(ctx, pcfg)
	if err != nil {
		return nil, fmt.Errorf("pool: %w", err)
	}
	s := &Server{
		cfg:       cfg,
		life:      ctx,
		dbTimeout: time.Duration(cfg.Checkout.DBTimeoutMS) * time.Millisecond,
		pool:      pool,
		metrics:   svc.NewMetrics(),
		threads:   make(chan struct{}, cfg.Checkout.ThreadsPerReplica),
		rng:       rand.New(rand.NewPCG(0, seed)), //nolint:gosec // simulation draws, not secrets
	}
	s.bg.cur = newRunWork(ctx)
	s.store = &Store{Pool: pool, Strategy: strategy, Iso: iso, Limit: cfg.Checkout.PerUserLimitCheck,
		Direct: cfg.Payment == nil, AppTime: s.appTime,
		OnAcquire: func(d time.Duration) { s.metrics.Observe(s.id("pool_wait_ns"), d.Nanoseconds()) }}
	s.retry = failsafe.With(retrypolicy.NewBuilder[Result]().
		HandleIf(func(r Result, _ error) bool {
			return r.Code == "40001" || r.Code == "timeout" || r.Code == "too_many_clients"
		}).
		WithMaxAttempts(max(1, int(cfg.Checkout.Retry.MaxAttempts))).
		ReturnLastFailure().
		WithDelayFunc(func(e failsafe.ExecutionAttempt[Result]) time.Duration { return s.backoff(e.Attempts()) }).
		OnRetry(func(failsafe.ExecutionEvent[Result]) { s.metrics.Inc(s.id("retries_total"), 1) }).
		Build())
	if p := cfg.Payment; p != nil {
		t := http.DefaultTransport.(*http.Transport).Clone()
		t.MaxIdleConnsPerHost = int(cfg.Checkout.ThreadsPerReplica)
		s.pay = &http.Client{Transport: otelhttp.NewTransport(t), Timeout: time.Duration(p.TimeoutMS) * time.Millisecond}
	}
	s.queue(0)
	return s, nil
}

func (s *Server) Close() { s.pool.Close() }

func (s *Server) Handler() http.Handler {
	mux := http.NewServeMux()
	mux.HandleFunc("POST /checkout", s.checkout)
	if s.pay != nil { // a webhook may refund: only with a payment link
		mux.HandleFunc("POST /webhooks/payments", s.webhook)
	}
	mux.HandleFunc("POST /admin/reset", s.reset)
	mux.HandleFunc("GET /admin/background", s.backgroundHandler)
	// The CLI polls inflight until it is 0 before it judges a run or resets for the next one.
	mux.HandleFunc("GET /admin/snapshot", func(w http.ResponseWriter, _ *http.Request) {
		svc.WriteJSON(w, http.StatusOK, map[string]int64{"inflight": s.inflight.Load()})
	})
	svc.MountAdmin(mux, s.metrics, func(ctx context.Context) error {
		ctx, cancel := context.WithTimeout(ctx, time.Second)
		defer cancel()
		return s.pool.Ping(ctx)
	})
	return mux
}

// id is a metric ID labelled with this checkout box.
func (s *Server) id(name string, labels ...string) string {
	return svc.MetricID(name, append([]string{"box", s.cfg.BoxID}, labels...)...)
}

func (s *Server) checkout(w http.ResponseWriter, r *http.Request) {
	s.inflight.Add(1)
	defer s.inflight.Add(-1)
	a, ok := parseAttempt(w, r)
	if !ok {
		s.respond(w, http.StatusBadRequest, reply{Outcome: "error", Code: "bad_request"})
		return
	}
	ctx := context.WithoutCancel(r.Context()) // a client that gives up does not stop the work (P2a D3)
	s.takeThread()
	defer func() { <-s.threads }() // held until the response is written, payment included (P2a D5)
	if s.cfg.Checkout.Idempotency {
		if owner, status, rep := s.claim(ctx, a.Key); !owner {
			s.respond(w, status, rep)
			return
		}
	}
	rep := s.execute(ctx, a)
	status := statusOf[rep.Outcome]
	if s.cfg.Checkout.Idempotency {
		s.finish(a.Key, status, rep)
	}
	if rep.Outcome == "ok" {
		s.metrics.Inc(svc.MetricID("orders_confirmed_total", "sku", a.SKU), 1)
	}
	s.respond(w, status, rep)
}

func parseAttempt(w http.ResponseWriter, r *http.Request) (Attempt, bool) {
	key := r.Header.Get("Idempotency-Key")
	req, errReq := strconv.ParseUint(r.Header.Get("X-Request-Id"), 10, 63) // orders.req is a bigint
	att, errAtt := strconv.ParseUint(r.Header.Get("X-Attempt"), 10, 32)
	var b checkoutReq
	errBody := svc.DecodeJSON(w, r, &b)
	if !keyRE.MatchString(key) || errReq != nil || req == 0 || errAtt != nil || errBody != nil || b.Qty == 0 || b.SKU == "" {
		return Attempt{}, false
	}
	return Attempt{Req: req, Attempt: uint32(att), Buyer: b.Buyer, SKU: b.SKU, Qty: b.Qty, Key: key}, true //nolint:gosec // ParseUint bounds att to 32 bits
}

func (s *Server) respond(w http.ResponseWriter, status int, rep reply) {
	s.metrics.Inc(s.id("requests_total", "outcome", rep.Outcome), 1)
	svc.WriteJSON(w, status, rep)
}

// takeThread blocks until one of threads_per_replica slots is free; queue_depth counts the waiters.
func (s *Server) takeThread() {
	select {
	case s.threads <- struct{}{}:
		return
	default:
	}
	s.queue(1)
	s.threads <- struct{}{}
	s.queue(-1)
}

func (s *Server) queue(d int) {
	s.qmu.Lock()
	s.waiting += d
	s.metrics.SetGauge(s.id("queue_depth"), float64(s.waiting))
	s.qmu.Unlock()
}

// execute runs reserve, then payment and its compensation when linked: captured confirms; authorized
// (delayed capture) confirms and starts captureLater; pending starts the status checks (when
// configured) and answers pending; an error cancels (P2b D15).
func (s *Server) execute(ctx context.Context, a Attempt) reply {
	res := s.reserve(ctx, a)
	if res.Outcome != "ok" || s.pay == nil {
		return reply{Outcome: res.Outcome, OrderID: res.Order, Code: res.Code}
	}
	p, err := s.charge(ctx, a, res.Order)
	switch {
	case err == nil && p.Status == "pending":
		if s.cfg.Payment.StatusCheck != nil {
			s.checkStatus(res.Order, p.ID)
		}
		return reply{Outcome: "pending", OrderID: res.Order}
	case err == nil:
		if s.land(func(c context.Context) error { return s.store.Confirm(c, res.Order, p.ID) }) != nil {
			return reply{Outcome: "error", OrderID: res.Order, Code: "shutdown"}
		}
		if p.Status == "authorized" {
			s.captureLater(res.Order, p.ID)
		}
		return reply{Outcome: "ok", OrderID: res.Order}
	}
	if s.land(func(c context.Context) error { return s.store.Cancel(c, res.Order) }) != nil {
		return reply{Outcome: "error", OrderID: res.Order, Code: "shutdown"}
	}
	return reply{Outcome: "payment_failed", OrderID: res.Order}
}

// reserve runs Store.Reserve under the DB retry policy, each try with its own db_timeout_ms
// deadline; an optimistic conflict re-runs the whole step after backoff(n), up to max_retries (P2a D7).
func (s *Server) reserve(ctx context.Context, a Attempt) Result {
	for rerun := 1; ; rerun++ {
		res, _ := s.retry.Get(func() (Result, error) { // never an error: ReturnLastFailure, fn returns nil
			c, cancel := context.WithTimeout(ctx, s.dbTimeout)
			defer cancel()
			res := s.store.Reserve(c, a)
			switch res.Code {
			case "40001", "timeout", "too_many_clients", "unique_violation": // the model's codes only (P6a-8)
				s.metrics.Inc(s.id("errors_total", "code", res.Code), 1)
			}
			return res, nil
		})
		if res.Code != "conflict" || rerun > int(s.store.Strategy.MaxRetries) {
			return res
		}
		s.metrics.Inc(s.id("retries_total"), 1)
		time.Sleep(s.backoff(rerun))
	}
}

// land retries a compensation on any error, each try under its own db_timeout_ms deadline and
// after backoff(n), with no cap, until it succeeds or the server shuts down (P2a D7, P2a-4).
func (s *Server) land(fn func(context.Context) error) error { return s.landIn(s.life, fn) }

// landIn is land until ctx ends (background work: a reset ends it too); an ended ctx runs nothing.
func (s *Server) landIn(ctx context.Context, fn func(context.Context) error) error {
	for n := 1; ctx.Err() == nil; n++ {
		c, cancel := context.WithTimeout(ctx, s.dbTimeout)
		err := fn(c)
		cancel()
		if err == nil {
			return nil
		}
		select {
		case <-time.After(s.backoff(n)):
		case <-ctx.Done():
		}
	}
	return ctx.Err()
}

func (s *Server) appTime() time.Duration {
	s.rmu.Lock()
	defer s.rmu.Unlock()
	return s.cfg.Checkout.AppTime.Sample(s.rng)
}

func (s *Server) backoff(n int) time.Duration { return s.delay(s.cfg.Checkout.Retry.Backoff, n) }

// delay is b's backoff before retry n, drawn from the replica RNG.
func (s *Server) delay(b Backoff, n int) time.Duration {
	s.rmu.Lock()
	defer s.rmu.Unlock()
	return b.delay(n, s.rng)
}

// reset zeroes the metrics, reseeds the replica RNG with PCG(seed, ReplicaSeed) and cancels the
// previous run's background work (outstanding back to 0).
func (s *Server) reset(w http.ResponseWriter, r *http.Request) {
	var req struct {
		Seed string `json:"seed"`
	}
	if err := svc.DecodeJSON(w, r, &req); err != nil || !seedRE.MatchString(req.Seed) {
		svc.WriteJSON(w, http.StatusBadRequest, reply{Outcome: "error", Code: "bad_request"})
		return
	}
	seed, _ := strconv.ParseUint(req.Seed, 16, 64) // seedRE guarantees 16 hex digits
	rs, _ := ReplicaSeed(s.cfg)                    // NewServer checked it
	s.rmu.Lock()
	s.rng = rand.New(rand.NewPCG(seed, rs)) //nolint:gosec // simulation draws, not secrets
	s.rmu.Unlock()
	s.bg.restart(s.life)
	s.metrics.Reset()
	s.queue(0) // republish the gauge Reset cleared
	svc.WriteJSON(w, http.StatusOK, map[string]string{"status": "ok"})
}
