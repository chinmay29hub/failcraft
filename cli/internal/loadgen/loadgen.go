// Package loadgen is the real-mode traffic generator (spec §8.7). It sends the engine's buyer
// schedule on an open model: every request leaves at its planned time whatever the servers are
// doing, latency is measured from the intended time, and a generator that cannot keep up fails
// the run instead of dropping requests.
package loadgen

import (
	"bytes"
	"cmp"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"slices"
	"strconv"
	"sync"
	"sync/atomic"
	"time"

	"github.com/chinmay29hub/failcraft/cli/internal/engine"
)

type Config struct {
	Target        string        // http://127.0.0.1:<lb port>
	Origin        string        // HTTP base URL for plans bypassing admission services
	MaxLag        time.Duration // default 50 ms
	ClientTimeout time.Duration // the buyers' timeout: Execute sets it from BuyerSchedule.timeout_ns (scenario buyers.timeout_ms, P2a D3)
	MaxInFlight   int           // default 20000
	Lookahead     time.Duration // default 200 ms: buyer goroutines start this early
	End           time.Duration // the request's duration; attempts intended at or after End are skipped, as in the model
	ledgerLimit   uint64        // zero uses the production limit
}

// Observer is called concurrently, once per completed request.
type Observer func(engine.LedgerEntry)

// Result is the run's ledger. Planned counts the requests known up front (first sends and
// double clicks); Sent counts the ledger entries, retries included.
type Result struct {
	Ledger                         []engine.LedgerEntry
	Planned, Sent, SkippedAfterEnd int
	MaxLag                         time.Duration
	// SKUByReq is the SKU of each request that was acknowledged with an order, for judging acknowledged orders the database lost.
	SKUByReq map[uint64]string
}

var (
	ErrBehind     = errors.New("traffic generator fell behind schedule")
	ErrOverload   = errors.New("too many requests in flight")
	ErrLedgerFull = errors.New("the ledger limit (1,000,000 requests) was reached: lower buyers or raise poll_ms")
)

const gateCookieName = "fc_gate"

type runner struct {
	cfg      Config
	endpoint string
	origin   string
	t0       time.Time
	obs      Observer
	client   *http.Client
	ctx      context.Context
	cancel   context.CancelCauseFunc
	nextReq  atomic.Uint64
	inflight atomic.Int64

	mu  sync.Mutex
	res Result
}

type gateSession struct {
	mu     sync.Mutex
	cookie *http.Cookie
}

func (s *gateSession) attach(r *http.Request) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.cookie != nil {
		r.AddCookie(s.cookie)
	}
}

func (s *gateSession) update(resp *http.Response) {
	for _, cookie := range resp.Cookies() {
		if cookie.Name == gateCookieName {
			s.mu.Lock()
			s.cookie = cookie
			s.mu.Unlock()
			return
		}
	}
}

type checkoutBody struct {
	Buyer uint32 `json:"buyer"`
	SKU   string `json:"sku"`
	Qty   uint32 `json:"qty"`
}

// Run sends plans with t0 as time zero. It returns when every buyer is done or the run is cancelled.
func Run(ctx context.Context, plans []engine.BuyerPlan, cfg Config, t0 time.Time, obs Observer) (Result, error) {
	target, err := checkoutURL("target", cfg.Target)
	if err != nil {
		return Result{}, err
	}
	var origin string
	if cfg.Origin != "" || slices.ContainsFunc(plans, func(p engine.BuyerPlan) bool { return p.Direct }) {
		origin, err = checkoutURL("origin", cfg.Origin)
		if err != nil {
			return Result{}, err
		}
	}
	if cfg.MaxLag <= 0 {
		cfg.MaxLag = 50 * time.Millisecond
	}
	if cfg.MaxInFlight <= 0 {
		cfg.MaxInFlight = 20000
	}
	if cfg.Lookahead <= 0 {
		cfg.Lookahead = 200 * time.Millisecond
	}
	if cfg.ledgerLimit == 0 {
		cfg.ledgerLimit = 1_000_000
	}
	tr := &http.Transport{MaxIdleConnsPerHost: 4096, ForceAttemptHTTP2: false, DisableCompression: true}
	defer tr.CloseIdleConnections()
	ctx, cancel := context.WithCancelCause(ctx)
	defer cancel(nil)
	r := &runner{
		cfg: cfg, endpoint: target, origin: origin, t0: t0, obs: obs, ctx: ctx, cancel: cancel,
		client: &http.Client{Transport: tr, Timeout: cfg.ClientTimeout},
	}

	plans = slices.Clone(plans)
	slices.SortStableFunc(plans, func(a, b engine.BuyerPlan) int { return cmp.Compare(a.SendNs, b.SendNs) })
	for _, p := range plans {
		r.res.Planned++
		if p.DoubleClickNs != nil {
			r.res.Planned++
		}
	}
	var wg sync.WaitGroup
	for i := range plans {
		p := &plans[i]
		if sleepUntil(ctx, t0.Add(dur(p.SendNs)-cfg.Lookahead)) != nil {
			break
		}
		body, _ := json.Marshal(checkoutBody{Buyer: p.Buyer, SKU: p.SKU, Qty: 1}) // cannot fail
		session := &gateSession{}
		wg.Go(func() { r.buyer(p, body, session) })
		if p.DoubleClickNs != nil {
			// one shot with the same key, never retried (A7)
			wg.Go(func() { r.send(p, body, session, 0, engine.KindDoubleClick, *p.DoubleClickNs) })
		}
	}
	wg.Wait()
	return r.res, context.Cause(ctx)
}

func checkoutURL(kind, raw string) (string, error) {
	u, err := url.Parse(raw)
	if err != nil || (u.Scheme != "http" && u.Scheme != "https") || u.Host == "" {
		return "", fmt.Errorf("loadgen: %s %q is not an http(s) base URL", kind, raw)
	}
	return u.JoinPath("checkout").String(), nil
}

// buyer preserves the idempotency key across admission polls and checkout retries.
func (r *runner) buyer(p *engine.BuyerPlan, body []byte, session *gateSession) {
	intended, kind := p.SendNs, engine.KindFirst
	var n uint32
	for {
		e, response, sent := r.send(p, body, session, n, kind, intended)
		if !sent {
			return
		}
		switch e.Outcome {
		case engine.OutcomeQueued:
			intended, kind = e.DoneNs+uint64(response.PollAfterMS)*uint64(time.Millisecond), engine.KindPoll
		case engine.OutcomeEntered:
			intended = max(e.DoneNs, uint64(*response.RetryAtMS)*uint64(time.Millisecond))
			kind = engine.KindPoll
		case engine.OutcomeError, engine.OutcomeTimeout:
			if int(n) >= len(p.RetryBackoffNs) {
				return
			}
			wait := p.RetryBackoffNs[n]
			if response.retryAfterNs > 0 {
				wait = response.retryAfterNs // a limiter's Retry-After replaces the backoff, as the model's D4
			}
			intended, kind = e.DoneNs+wait, engine.KindRetry
			n++
		default:
			return
		}
		if kind == engine.KindPoll && p.PatienceNs != nil && max(intended, p.ArriveNs)-p.ArriveNs >= *p.PatienceNs {
			return
		}
	}
}

// send makes one attempt intended at intendedNs. sent is false when nothing was recorded: the
// attempt falls after End, or the run is ending.
func (r *runner) send(p *engine.BuyerPlan, body []byte, session *gateSession, attempt uint32, kind string, intendedNs uint64) (e engine.LedgerEntry, rep reply, sent bool) {
	intended := dur(intendedNs)
	if r.cfg.End > 0 && intended >= r.cfg.End {
		r.mu.Lock()
		r.res.SkippedAfterEnd++
		r.mu.Unlock()
		return e, rep, false
	}
	if sleepUntil(r.ctx, r.t0.Add(intended)) != nil {
		return e, rep, false
	}
	req := r.nextReq.Add(1)
	if req > r.cfg.ledgerLimit {
		r.cancel(ErrLedgerFull)
		return e, rep, false
	}
	at := time.Since(r.t0)
	lag := at - intended
	if lag > r.cfg.MaxLag {
		r.cancel(fmt.Errorf("%w: request %d late by %s (limit %s)", ErrBehind, req, lag, r.cfg.MaxLag))
		return e, rep, false
	}
	if n := r.inflight.Add(1); n > int64(r.cfg.MaxInFlight) {
		r.cancel(fmt.Errorf("%w: request %d would be number %d (limit %d)", ErrOverload, req, n, r.cfg.MaxInFlight))
		return e, rep, false
	}
	defer r.inflight.Add(-1)
	r.mu.Lock()
	r.res.MaxLag = max(r.res.MaxLag, lag)
	r.mu.Unlock()

	status, resp, retryAfter, err := r.post(p, req, attempt, body, session)
	done := time.Since(r.t0)
	if r.ctx.Err() != nil {
		return e, rep, false // the run failed or was cancelled: no partial ledger
	}
	e = engine.LedgerEntry{
		Req: req, Buyer: p.Buyer, Attempt: attempt, Kind: kind, Key: p.Key,
		IntendedNs: intendedNs, SentNs: nanos(at), DoneNs: nanos(done),
		Status: uint16(status), //nolint:gosec // an HTTP status code, or 0
	}
	if json.Unmarshal(resp, &rep) != nil {
		rep = reply{}
	}
	// shortcut: the HTTP-date form is ignored; every rendered limiter sends whole seconds
	if s, perr := strconv.ParseUint(retryAfter, 10, 32); status == http.StatusTooManyRequests && perr == nil {
		rep.retryAfterNs = s * uint64(time.Second)
	}
	e.Outcome, e.Code = classify(status, rep, err)
	if rep.OrderID != 0 {
		e.Order = &rep.OrderID
	}
	r.mu.Lock()
	r.res.Ledger = append(r.res.Ledger, e)
	if e.Outcome == engine.OutcomeOK && e.Order != nil {
		if r.res.SKUByReq == nil {
			r.res.SKUByReq = map[uint64]string{}
		}
		r.res.SKUByReq[req] = p.SKU
	}
	r.res.Sent++
	r.mu.Unlock()
	if r.obs != nil {
		r.obs(e)
	}
	return e, rep, true
}

// post sends one checkout request. A transport or body-read error comes back with status 0.
func (r *runner) post(p *engine.BuyerPlan, req uint64, attempt uint32, body []byte, session *gateSession) (status int, respBody []byte, retryAfter string, err error) {
	endpoint := r.endpoint
	if p.Direct {
		endpoint = r.origin
	}
	hr, err := http.NewRequestWithContext(r.ctx, http.MethodPost, endpoint, bytes.NewReader(body))
	if err != nil {
		return 0, nil, "", err
	}
	hr.Header.Set("Idempotency-Key", p.Key)
	hr.Header.Set("X-Request-Id", strconv.FormatUint(req, 10))
	hr.Header.Set("X-Attempt", strconv.FormatUint(uint64(attempt), 10))
	hr.Header.Set("Content-Type", "application/json")
	hr.Header.Set("Failcraft-Bot-Score", strconv.FormatUint(uint64(p.BotScore), 10))
	hr.Header.Set("X-Failcraft-Buyer", strconv.FormatUint(uint64(p.Buyer), 10)) // the key of consistent-hash balancers and per-client limits
	hr.Header.Set("Failcraft-Actor", "human")
	if p.Bot {
		hr.Header.Set("Failcraft-Actor", "bot")
	}
	session.attach(hr)
	resp, err := r.client.Do(hr)
	if err != nil {
		return 0, nil, "", err
	}
	defer func() { _ = resp.Body.Close() }()
	session.update(resp)
	b, err := io.ReadAll(io.LimitReader(resp.Body, 64<<10))
	if err != nil {
		return 0, nil, "", err
	}
	return resp.StatusCode, b, resp.Header.Get("Retry-After"), nil
}

func sleepUntil(ctx context.Context, t time.Time) error {
	tm := time.NewTimer(time.Until(t))
	defer tm.Stop()
	select {
	case <-ctx.Done():
		return ctx.Err()
	case <-tm.C:
		return nil
	}
}

// dur converts schedule nanoseconds (at most 2^53-1, P1 contract) to a Duration.
func dur(ns uint64) time.Duration { return time.Duration(ns) } //nolint:gosec // see above

// nanos converts an offset from t0 to wire nanoseconds, clamped at 0.
func nanos(d time.Duration) uint64 { return uint64(max(d, 0)) } //nolint:gosec // clamped at 0
