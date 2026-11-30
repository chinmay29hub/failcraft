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
	MaxLag        time.Duration // default 50 ms
	ClientTimeout time.Duration // the buyers' timeout: Execute sets it from BuyerSchedule.timeout_ns (scenario buyers.timeout_ms, P2a D3)
	MaxInFlight   int           // default 20000
	Lookahead     time.Duration // default 200 ms: buyer goroutines start this early
	End           time.Duration // the request's duration; attempts intended at or after End are skipped, as in the model
}

// Observer is called concurrently, once per completed request.
type Observer func(engine.LedgerEntry)

// Result is the run's ledger. Planned counts the requests known up front (first sends and
// double clicks); Sent counts the ledger entries, retries included.
type Result struct {
	Ledger                         []engine.LedgerEntry
	Planned, Sent, SkippedAfterEnd int
	MaxLag                         time.Duration
}

var (
	ErrBehind   = errors.New("traffic generator fell behind schedule")
	ErrOverload = errors.New("too many requests in flight")
)

type runner struct {
	cfg      Config
	endpoint string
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

type checkoutBody struct {
	Buyer uint32 `json:"buyer"`
	SKU   string `json:"sku"`
	Qty   uint32 `json:"qty"`
}

// Run sends plans to cfg.Target with t0 as time zero. It returns when every buyer is done, or with
// ErrBehind, ErrOverload or the context's error once the run was cancelled.
func Run(ctx context.Context, plans []engine.BuyerPlan, cfg Config, t0 time.Time, obs Observer) (Result, error) {
	u, err := url.Parse(cfg.Target)
	if err != nil || (u.Scheme != "http" && u.Scheme != "https") || u.Host == "" {
		return Result{}, fmt.Errorf("loadgen: target %q is not an http(s) base URL", cfg.Target)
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
	tr := &http.Transport{MaxIdleConnsPerHost: 4096, ForceAttemptHTTP2: false, DisableCompression: true}
	defer tr.CloseIdleConnections()
	ctx, cancel := context.WithCancelCause(ctx)
	defer cancel(nil)
	r := &runner{
		cfg: cfg, endpoint: u.JoinPath("checkout").String(), t0: t0, obs: obs, ctx: ctx, cancel: cancel,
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
		wg.Go(func() { r.buyer(p, body) })
		if p.DoubleClickNs != nil {
			// one shot with the same key, never retried (A7)
			wg.Go(func() { r.send(p, body, 0, engine.KindDoubleClick, *p.DoubleClickNs) })
		}
	}
	wg.Wait()
	return r.res, context.Cause(ctx)
}

// buyer runs the primary chain: the first send, then a retry with the same key after each error
// or timeout, while backoffs remain (P2a D3).
func (r *runner) buyer(p *engine.BuyerPlan, body []byte) {
	intended, kind := p.SendNs, engine.KindFirst
	for n := uint32(0); ; n++ {
		e, sent := r.send(p, body, n, kind, intended)
		if !sent || (e.Outcome != engine.OutcomeError && e.Outcome != engine.OutcomeTimeout) || int(n) >= len(p.RetryBackoffNs) {
			return
		}
		intended, kind = e.DoneNs+p.RetryBackoffNs[n], engine.KindRetry
	}
}

// send makes one attempt intended at intendedNs. sent is false when nothing was recorded: the
// attempt falls after End, or the run is ending.
func (r *runner) send(p *engine.BuyerPlan, body []byte, attempt uint32, kind string, intendedNs uint64) (e engine.LedgerEntry, sent bool) {
	intended := dur(intendedNs)
	if r.cfg.End > 0 && intended >= r.cfg.End {
		r.mu.Lock()
		r.res.SkippedAfterEnd++
		r.mu.Unlock()
		return e, false
	}
	if sleepUntil(r.ctx, r.t0.Add(intended)) != nil {
		return e, false
	}
	req := r.nextReq.Add(1)
	at := time.Since(r.t0)
	lag := at - intended
	if lag > r.cfg.MaxLag {
		r.cancel(fmt.Errorf("%w: request %d late by %s (limit %s)", ErrBehind, req, lag, r.cfg.MaxLag))
		return e, false
	}
	if n := r.inflight.Add(1); n > int64(r.cfg.MaxInFlight) {
		r.cancel(fmt.Errorf("%w: request %d would be number %d (limit %d)", ErrOverload, req, n, r.cfg.MaxInFlight))
		return e, false
	}
	defer r.inflight.Add(-1)
	r.mu.Lock()
	r.res.MaxLag = max(r.res.MaxLag, lag)
	r.mu.Unlock()

	status, resp, err := r.post(p.Key, req, attempt, body)
	done := time.Since(r.t0)
	if r.ctx.Err() != nil {
		return e, false // the run failed or was cancelled: no partial ledger
	}
	e = engine.LedgerEntry{
		Req: req, Buyer: p.Buyer, Attempt: attempt, Kind: kind, Key: p.Key,
		IntendedNs: intendedNs, SentNs: nanos(at), DoneNs: nanos(done),
		Status: uint16(status), //nolint:gosec // an HTTP status code, or 0
	}
	e.Outcome, e.Code = Classify(status, resp, err)
	var rep reply
	if json.Unmarshal(resp, &rep) == nil && rep.OrderID != 0 {
		e.Order = &rep.OrderID
	}
	r.mu.Lock()
	r.res.Ledger = append(r.res.Ledger, e)
	r.res.Sent++
	r.mu.Unlock()
	if r.obs != nil {
		r.obs(e)
	}
	return e, true
}

// post sends one checkout request. A transport or body-read error comes back with status 0.
func (r *runner) post(key string, req uint64, attempt uint32, body []byte) (int, []byte, error) {
	hr, err := http.NewRequestWithContext(r.ctx, http.MethodPost, r.endpoint, bytes.NewReader(body))
	if err != nil {
		return 0, nil, err
	}
	hr.Header.Set("Idempotency-Key", key)
	hr.Header.Set("X-Request-Id", strconv.FormatUint(req, 10))
	hr.Header.Set("X-Attempt", strconv.FormatUint(uint64(attempt), 10))
	hr.Header.Set("Content-Type", "application/json")
	resp, err := r.client.Do(hr)
	if err != nil {
		return 0, nil, err
	}
	defer func() { _ = resp.Body.Close() }()
	b, err := io.ReadAll(io.LimitReader(resp.Body, 64<<10))
	if err != nil {
		return 0, nil, err
	}
	return resp.StatusCode, b, nil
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
