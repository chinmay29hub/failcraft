package checkout

import (
	"context"
	crand "crypto/rand"
	"database/sql"
	"errors"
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
	"go.temporal.io/sdk/client"

	"github.com/chinmay29hub/failcraft/services/internal/mq"
	"github.com/chinmay29hub/failcraft/services/internal/svc"
	"github.com/chinmay29hub/failcraft/services/internal/vstock"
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
	cfg           Config
	life          context.Context // ends at shutdown; stops compensation retries
	dbTimeout     time.Duration
	pool          *pgxpool.Pool // nil with the mysql dialect
	side          sideDB        // idempotency keys, order status, refund ids, health: in the store's dialect
	store         Stock
	stockStrategy Strategy
	metrics       *svc.Metrics
	retry         failsafe.Executor[Result]
	pay           *http.Client  // nil without a payment link
	saga          client.Client // nil unless the checkout pays through the order saga
	sagaRun       atomic.Value  // string: a nonce per reset, so a key reused by the next run starts a new workflow
	threads       chan struct{} // one token per busy thread; blocked senders queue FIFO
	valkey        StockKV       // whichever KV stock the design names; the field keeps its first name
	broker        mq.Bus
	admission     *admission

	qmu     sync.Mutex
	waiting int // requests queued for a thread

	inflight        atomic.Int64 // checkout requests being handled: on a thread or queued for one, client gone or not
	paymentWindowMS atomic.Uint64

	bg background // status checks and delayed captures of the current run

	rmu sync.Mutex
	rng *rand.Rand // PCG(seed, ReplicaSeed): app_time and full_jitter draws
}

// NewServer opens a checkout backed by Postgres only.
func NewServer(ctx context.Context, cfg Config, dsn string) (*Server, error) {
	return NewServerWithEndpoints(ctx, cfg, dsn, StockEndpoints{})
}

// StockEndpoints holds the connection details kept outside the design config.
type StockEndpoints struct {
	ValkeyAddr     string
	ValkeyPassword string
	MemcachedAddr  string // FAILCRAFT_MEMCACHED
	DynamoEndpoint string // FAILCRAFT_DYNAMODB, a private http URL
	AMQPURL        string
}

// NewServerWithEndpoints opens the order pool and any stock or queue clients for this replica.
func NewServerWithEndpoints(ctx context.Context, cfg Config, dsn string, endpoints StockEndpoints) (*Server, error) {
	if err := cfg.validate(); err != nil {
		return nil, err
	}
	seed, err := ReplicaSeed(cfg)
	if err != nil {
		return nil, err
	}
	admission, err := newAdmission(cfg)
	if err != nil {
		return nil, err
	}
	strategy, _ := ParseStrategy(cfg.Store.Strategy) // validated
	var pool *pgxpool.Pool
	var db *sql.DB
	var side sideDB
	if cfg.StoreDialect == "mysql" {
		if db, err = openMySQL(dsn, int(cfg.Checkout.PoolSize), cfg.PinnedShare); err != nil { //nolint:gosec // validate bounds pool_size to int32
			return nil, err
		}
		side = mySide{db}
	} else {
		pcfg, err := pgxpool.ParseConfig(dsn)
		if err != nil {
			return nil, fmt.Errorf("dsn: %w", err)
		}
		pcfg.MaxConns = int32(cfg.Checkout.PoolSize) //nolint:gosec // validate bounds pool_size to int32
		pcfg.MinConns = 0
		pcfg.ConnConfig.Tracer = otelpgx.NewTracer() // a no-op provider until svc.SetupOTel installs one
		if pool, err = pgxpool.NewWithConfig(ctx, pcfg); err != nil {
			return nil, fmt.Errorf("pool: %w", err)
		}
		side = pgSide{pool}
	}
	s := &Server{
		cfg:           cfg,
		life:          ctx,
		dbTimeout:     time.Duration(cfg.Checkout.DBTimeoutMS) * time.Millisecond,
		pool:          pool,
		side:          side,
		stockStrategy: strategy,
		metrics:       svc.NewMetrics(),
		threads:       make(chan struct{}, cfg.Checkout.ThreadsPerReplica),
		admission:     admission,
		rng:           rand.New(rand.NewPCG(0, seed)), //nolint:gosec // simulation draws, not secrets
	}
	if err := s.connectStock(endpoints); err != nil {
		s.Close()
		return nil, err
	}
	var publish func(context.Context, string, mq.Message) error
	if s.broker != nil {
		publish = s.broker.Publish
	}
	deps := StockDeps{
		AppTime: func(c context.Context) error {
			if sleep(c, s.appTime()) {
				return nil
			}
			return c.Err()
		},
		OnAcquire:       func(d time.Duration) { s.metrics.Observe(s.id("pool_wait_ns"), d.Nanoseconds()) },
		Observe:         s.metrics.Observe,
		Inc:             s.metrics.Inc,
		Rand:            s.stockRand,
		StoreBox:        cfg.Store.BoxID,
		PaymentWindowMS: s.paymentWindowMS.Load,
		Valkey:          s.valkey,
		Publish:         publish,
		Retry:           s.retryReserve,
		Land:            s.land,
	}
	if db != nil {
		s.store, err = NewMySQLStock(cfg, db, deps)
	} else {
		s.store, err = NewStock(cfg, pool, deps)
	}
	if err != nil {
		s.Close()
		return nil, err
	}
	s.bg.cur = newRunWork(ctx)
	s.retry = failsafe.With(retrypolicy.NewBuilder[Result]().
		HandleIf(func(r Result, _ error) bool {
			return r.Code == "40001" || r.Code == "deadlock" || r.Code == "timeout" || r.Code == "too_many_clients"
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
	if sg := cfg.Saga; sg != nil {
		s.sagaRun.Store(crand.Text())
		if s.saga, err = client.Dial(client.Options{HostPort: sg.Address, Namespace: sg.Namespace}); err != nil {
			s.Close()
			return nil, fmt.Errorf("checkout saga: %w", err)
		}
	}
	s.queue(0)
	return s, nil
}

func (s *Server) connectStock(endpoints StockEndpoints) error {
	if s.cfg.Store.Kind != "cache_kv" && s.cfg.Store.Kind != "nosql" {
		return nil
	}
	var err error
	switch s.cfg.StoreDialect {
	case "memcached":
		if endpoints.MemcachedAddr == "" {
			return errors.New("FAILCRAFT_MEMCACHED is required for memcached checkout")
		}
		onZero := "success"
		if st, perr := ParseStrategy(s.cfg.Store.Strategy); perr == nil && st.OnZero != "" {
			onZero = st.OnZero
		}
		s.valkey = NewMemcachedStock(endpoints.MemcachedAddr, onZero)
	case "dynamodb":
		var buckets uint32
		if st, perr := ParseStrategy(s.cfg.Store.Strategy); perr == nil && st.Kind == "bucketed" {
			buckets = st.Buckets
		}
		s.valkey, err = NewDynamoStock(endpoints.DynamoEndpoint, buckets)
	default:
		if endpoints.ValkeyAddr == "" {
			return errors.New("FAILCRAFT_VALKEY is required for cache_kv checkout")
		}
		s.valkey, err = vstock.New(endpoints.ValkeyAddr, endpoints.ValkeyPassword)
	}
	if err != nil {
		return fmt.Errorf("checkout stock: %w", err)
	}
	q := s.cfg.Queue
	if q == nil {
		return nil
	}
	if endpoints.AMQPURL == "" {
		return errors.New("FAILCRAFT_AMQP is required for direct checkout")
	}
	s.broker, err = mq.Open(context.Background(), endpoints.AMQPURL, q.Broker)
	if err != nil {
		return fmt.Errorf("checkout queue: %w", err)
	}
	return s.broker.Declare(q.Name)
}

func (s *Server) Close() {
	if s.saga != nil {
		s.saga.Close()
	}
	if s.broker != nil {
		_ = s.broker.Close()
	}
	if s.valkey != nil {
		s.valkey.Close()
	}
	s.side.close()
}

func (s *Server) Handler() http.Handler {
	mux := http.NewServeMux()
	mux.HandleFunc("POST /checkout", s.checkout)
	if s.pay != nil { // a webhook may refund: only with a payment link
		mux.HandleFunc("POST /webhooks/payments", s.webhook)
	}
	if s.saga != nil { // the saga worker's Confirm and Cancel activities
		mux.HandleFunc("POST /internal/saga/confirm", s.sagaConfirm)
		mux.HandleFunc("POST /internal/saga/cancel", s.sagaCancel)
	}
	mux.HandleFunc("GET /product/{sku}", s.product)
	mux.HandleFunc("POST /admin/reset", s.reset)
	mux.HandleFunc("GET /admin/background", s.backgroundHandler)
	// The CLI polls inflight until it is 0 before it judges a run or resets for the next one.
	mux.HandleFunc("GET /admin/snapshot", func(w http.ResponseWriter, _ *http.Request) {
		svc.WriteJSON(w, http.StatusOK, map[string]int64{"inflight": s.inflight.Load()})
	})
	svc.MountAdmin(mux, s.metrics, func(ctx context.Context) error {
		ctx, cancel := context.WithTimeout(ctx, time.Second)
		defer cancel()
		if err := s.side.ping(ctx); err != nil {
			return err
		}
		if s.valkey != nil {
			_, err := s.valkey.Get(ctx, "")
			return err
		}
		return nil
	})
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Method == http.MethodPost && r.URL.Path == "/admin/metrics/drain" {
			if s.valkey != nil {
				s.metrics.SetGauge(svc.MetricID("queue_depth", "box", s.cfg.Store.BoxID), float64(s.valkey.Inflight()))
			}
			if s.cfg.LB != "" {
				s.metrics.SetGauge(svc.MetricID("backend_inflight", "backend", s.backendName(), "box", s.cfg.LB), float64(s.inflight.Load()))
			}
		}
		mux.ServeHTTP(w, r)
	})
}

// backendName is how the load balancer knows this replica: "<box>-<n>" on Docker, the pod name on Kubernetes.
func (s *Server) backendName() string {
	if s.cfg.Replica == 0 {
		return s.cfg.PodName
	}
	return fmt.Sprintf("%s-%d", s.cfg.BoxID, s.cfg.Replica)
}

// product is the cacheable origin page behind a CDN: it counts one origin request per call, labelled with the
// CDN box that sent it (X-Failcraft-Via), or this box when a buyer calls it directly.
func (s *Server) product(w http.ResponseWriter, r *http.Request) {
	via := r.Header.Get("X-Failcraft-Via")
	if via == "" {
		via = s.cfg.BoxID
	}
	s.metrics.Inc(svc.MetricID("origin_requests_total", "box", via), 1)
	svc.WriteJSON(w, http.StatusOK, map[string]string{"sku": r.PathValue("sku")})
}

// id is a metric ID labelled with this checkout box.
func (s *Server) id(name string, labels ...string) string {
	return svc.MetricID(name, append([]string{"box", s.cfg.BoxID}, labels...)...)
}

func (s *Server) checkout(w http.ResponseWriter, r *http.Request) {
	s.inflight.Add(1)
	defer s.inflight.Add(-1)
	a, ok := parseAttempt(w, r)
	if !ok || (s.stockStrategy.Kind == "row_per_unit" && a.Qty != 1) {
		s.respond(w, http.StatusBadRequest, reply{Outcome: "error", Code: "bad_request"})
		return
	}
	if rel := s.cfg.Release; rel != nil {
		s.metrics.Inc(svc.MetricID("canary_requests_total", "box", rel.Box), 1)
		if rand.Float64() < rel.FailRate { //nolint:gosec // simulation draw, not a secret
			s.metrics.Inc(s.id("errors_total", "code", "bad_release"), 1)
			s.respond(w, http.StatusServiceUnavailable, reply{Outcome: "error", Code: "bad_release"})
			return
		}
	}
	ctx := context.WithoutCancel(r.Context()) // a client that gives up does not stop the work (P2a D3)
	s.takeThread()
	defer func() { <-s.threads }() // held until the response is written, payment included (P2a D5)
	if !s.admission.permits(r, a.Buyer) {
		s.respond(w, http.StatusForbidden, reply{Outcome: "blocked"})
		return
	}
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
	if rep.Outcome == "ok" && !s.asyncCheckout() {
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

// execute runs reserve, then payment and compensation when linked. With expiry enabled an
// unknown timeout leaves the hold pending, and a capture that loses to cancellation is refunded.
func (s *Server) execute(ctx context.Context, a Attempt) reply {
	res := s.reserve(ctx, a)
	if res.Outcome != "ok" || s.pay == nil || s.asyncCheckout() {
		return reply{Outcome: res.Outcome, OrderID: res.Order, Code: res.Code}
	}
	if s.saga != nil {
		return s.executeSaga(ctx, a, res.Order)
	}
	p, err := s.charge(ctx, a, res.Order)
	switch {
	case err == nil && p.Status == "pending":
		if s.cfg.Payment.StatusCheck != nil {
			s.checkStatus(res.Order, p.ID)
		}
		return reply{Outcome: "pending", OrderID: res.Order}
	case err == nil:
		var confirmed bool
		if s.land(func(c context.Context) (err error) {
			confirmed, err = s.store.Confirm(c, res.Order, p.ID)
			return err
		}) != nil {
			return reply{Outcome: "error", OrderID: res.Order, Code: "shutdown"}
		}
		return s.afterConfirm(res.Order, p, confirmed)
	case s.cfg.expiryEnabled() && paymentTimedOut(err):
		return reply{Outcome: "pending", OrderID: res.Order}
	}
	if s.land(func(c context.Context) error { return s.store.Cancel(c, res.Order, "payment_failed") }) != nil {
		return reply{Outcome: "error", OrderID: res.Order, Code: "shutdown"}
	}
	return reply{Outcome: "payment_failed", OrderID: res.Order}
}

// afterConfirm answers the buyer once Confirm ran. With expiry enabled a Confirm that lost to the expiry
// (confirmed false) finds the order cancelled and refunds a captured payment.
func (s *Server) afterConfirm(order uint64, p payment, confirmed bool) reply {
	if s.cfg.expiryEnabled() && !confirmed {
		status, err := s.orderStatus(s.life, order)
		if err != nil {
			return reply{Outcome: "error", OrderID: order, Code: codeOf(err)}
		}
		if status == "cancelled" {
			if p.Status == "captured" {
				if err := s.refundExpired(s.life, p.ID, order); err != nil {
					return reply{Outcome: "error", OrderID: order, Code: codeOf(err)}
				}
			}
			return reply{Outcome: "payment_failed", OrderID: order}
		}
	}
	if p.Status == "authorized" {
		s.captureLater(order, p.ID)
	}
	return reply{Outcome: "ok", OrderID: order}
}

func (s *Server) asyncCheckout() bool { return s.cfg.Queue != nil || s.cfg.outboxEnabled() }

// reserve runs Stock.Reserve under the DB retry policy, each try with its own db_timeout_ms
// deadline; an optimistic conflict re-runs the whole step after backoff(n), up to max_retries (P2a D7).
func (s *Server) reserve(ctx context.Context, a Attempt) Result {
	if s.cfg.Store.Kind == "cache_kv" {
		return s.store.Reserve(ctx, a) // the implementation retries SQL without claiming again
	}
	for rerun := 1; ; rerun++ {
		res := s.retryReserve(ctx, func(c context.Context) Result { return s.store.Reserve(c, a) })
		if res.Code != "conflict" || rerun > int(s.stockStrategy.MaxRetries) {
			return res
		}
		s.metrics.Inc(s.id("retries_total"), 1)
		time.Sleep(s.backoff(rerun))
	}
}

func (s *Server) retryReserve(ctx context.Context, reserve func(context.Context) Result) Result {
	res, _ := s.retry.Get(func() (Result, error) { // ReturnLastFailure preserves the last result
		c, cancel := context.WithTimeout(ctx, s.dbTimeout)
		defer cancel()
		res := reserve(c)
		switch res.Code {
		case "40001", "deadlock", "timeout", "too_many_clients", "unique_violation": // the model's codes only (P6a-8)
			s.metrics.Inc(s.id("errors_total", "code", res.Code), 1)
		}
		return res, nil
	})
	return res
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

func (s *Server) stockRand() uint64 {
	s.rmu.Lock()
	defer s.rmu.Unlock()
	return s.rng.Uint64()
}

func (s *Server) backoff(n int) time.Duration { return s.delay(s.cfg.Checkout.Retry.Backoff, n) }

// delay is b's backoff before retry n, drawn from the replica RNG.
func (s *Server) delay(b Backoff, n int) time.Duration {
	s.rmu.Lock()
	defer s.rmu.Unlock()
	return b.delay(n, s.rng)
}

// reset sets the payment window, reseeds the replica RNG with PCG(seed, ReplicaSeed), zeroes
// metrics and cancels the previous run's background work.
func (s *Server) reset(w http.ResponseWriter, r *http.Request) {
	var req struct {
		Seed            string `json:"seed"`
		PaymentWindowMS uint64 `json:"payment_window_ms"`
		AdmissionEpoch  string `json:"admission_epoch"`
	}
	if err := svc.DecodeJSON(w, r, &req); err != nil || !seedRE.MatchString(req.Seed) || (s.admission != nil && (req.AdmissionEpoch == "" || len(req.AdmissionEpoch) > 64)) {
		svc.WriteJSON(w, http.StatusBadRequest, reply{Outcome: "error", Code: "bad_request"})
		return
	}
	seed, _ := strconv.ParseUint(req.Seed, 16, 64) // seedRE guarantees 16 hex digits
	rs, _ := ReplicaSeed(s.cfg)                    // NewServer checked it
	s.rmu.Lock()
	s.rng = rand.New(rand.NewPCG(seed, rs)) //nolint:gosec // simulation draws, not secrets
	s.rmu.Unlock()
	s.paymentWindowMS.Store(req.PaymentWindowMS)
	if s.saga != nil {
		s.sagaRun.Store(crand.Text())
	}
	if s.admission != nil {
		s.admission.epoch.Store(&req.AdmissionEpoch)
	}
	s.bg.restart(s.life)
	s.metrics.Reset()
	s.queue(0) // republish the gauge Reset cleared
	svc.WriteJSON(w, http.StatusOK, map[string]string{"status": "ok"})
}
