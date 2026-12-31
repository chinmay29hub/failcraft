package loadgen

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"net/http/httptest"
	"net/url"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"syscall"
	"testing"
	"time"

	"github.com/chinmay29hub/failcraft/cli/internal/engine"
)

const ms = uint64(time.Millisecond)

// server is a fake checkout: handle decides each response; every request's headers and body are kept.
type server struct {
	*httptest.Server
	mu   sync.Mutex
	seen []seenReq
}

type seenReq struct {
	key, req, attempt, ctype string
	body                     map[string]any
}

func newServer(t *testing.T, handle func(w http.ResponseWriter, r *http.Request, buyer int)) *server {
	t.Helper()
	s := &server{}
	release := make(chan struct{})
	s.Server = httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Method != http.MethodPost || r.URL.Path != "/checkout" {
			http.Error(w, "bad route", http.StatusNotFound)
			return
		}
		var body map[string]any
		_ = json.NewDecoder(r.Body).Decode(&body)
		s.mu.Lock()
		s.seen = append(s.seen, seenReq{
			key: r.Header.Get("Idempotency-Key"), req: r.Header.Get("X-Request-Id"),
			attempt: r.Header.Get("X-Attempt"), ctype: r.Header.Get("Content-Type"), body: body,
		})
		s.mu.Unlock()
		buyer, _ := body["buyer"].(float64)
		select {
		case <-release:
			return
		default:
		}
		handle(w, r, int(buyer))
	}))
	t.Cleanup(s.Close)
	t.Cleanup(func() { close(release) }) // runs first: unblocks hanging handlers so Close returns
	return s
}

func respond(w http.ResponseWriter, status int, body string) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_, _ = w.Write([]byte(body))
}

func okHandler(w http.ResponseWriter, _ *http.Request, buyer int) {
	respond(w, 200, fmt.Sprintf(`{"outcome":"ok","order_id":%d}`, buyer+1))
}

// hang blocks until the client gives up or the test ends.
func hang(_ http.ResponseWriter, r *http.Request, _ int) { <-r.Context().Done() }

func plan(buyer uint32, sendNs uint64, backoff ...uint64) engine.BuyerPlan {
	return engine.BuyerPlan{
		Buyer: buyer, Rank: buyer, SKU: "sku-0", ArriveNs: sendNs, SendNs: sendNs,
		Key: fmt.Sprintf("b%d-i0", buyer), RetryBackoffNs: backoff,
	}
}

func cfg(target string) Config { return Config{Target: target, ClientTimeout: 2 * time.Second} }

// offSchedule lists the sends more than 10 ms from their intended time.
func offSchedule(l []engine.LedgerEntry) []string {
	var late []string
	for _, e := range l {
		if lag := dur(e.SentNs) - dur(e.IntendedNs); lag >= 10*time.Millisecond || lag <= -10*time.Millisecond {
			late = append(late, fmt.Sprintf("req %d (buyer %d %s) sent-intended %s", e.Req, e.Buyer, e.Kind, lag))
		}
	}
	return late
}

// retryTiming runs a timing-sensitive scenario up to three times. On a loaded machine the OS can
// deschedule the whole process for 10-50 ms (bare Go timers included, seen at load average > 8 on
// 8 cores), so one late run is noise; a generator that waits on the server is late on every try.
// run makes its structural checks itself and returns the sends that were off schedule (or the
// ErrBehind message when a stall passed MaxLag).
func retryTiming(t *testing.T, run func() (late []string)) {
	t.Helper()
	for try := 1; try <= 3; try++ {
		late := run()
		if len(late) == 0 || t.Failed() {
			return
		}
		t.Logf("try %d: %d sends off schedule, first: %s", try, len(late), late[0])
	}
	t.Error("sends were more than 10ms off schedule on all 3 tries")
}

// maxLag is the largest sent-intended in the ledger, which Result.MaxLag must equal.
func maxLag(l []engine.LedgerEntry) time.Duration {
	var m time.Duration
	for _, e := range l {
		m = max(m, dur(e.SentNs)-dur(e.IntendedNs))
	}
	return m
}

func TestSendsEveryPlannedRequestOnSchedule(t *testing.T) {
	var plans []engine.BuyerPlan
	for i := range uint32(100) {
		p := plan(i, uint64(i)*2*ms) // 100 plans over 200 ms
		if i%10 == 0 {
			dc := p.SendNs + 5*ms
			p.DoubleClickNs = &dc
		}
		plans = append(plans, p)
	}
	retryTiming(t, func() []string {
		srv := newServer(t, okHandler)
		var observed atomic.Int64
		res, err := Run(context.Background(), plans, cfg(srv.URL), time.Now().Add(50*time.Millisecond),
			func(engine.LedgerEntry) { observed.Add(1) })
		if errors.Is(err, ErrBehind) {
			return []string{err.Error()} // the same OS stall, past MaxLag
		}
		if err != nil {
			t.Fatal(err)
		}
		if len(res.Ledger) != 110 || res.Planned != 110 || res.Sent != 110 || res.SkippedAfterEnd != 0 {
			t.Fatalf("entries %d planned %d sent %d skipped %d, want 110/110/110/0",
				len(res.Ledger), res.Planned, res.Sent, res.SkippedAfterEnd)
		}
		if observed.Load() != 110 {
			t.Errorf("observer called %d times, want 110", observed.Load())
		}
		perKind := map[string]int{}
		reqs := map[uint64]bool{}
		for _, e := range res.Ledger {
			perKind[fmt.Sprintf("%d/%s", e.Buyer, e.Kind)]++
			reqs[e.Req] = true
			want := plans[e.Buyer].SendNs
			if e.Kind == engine.KindDoubleClick {
				want = *plans[e.Buyer].DoubleClickNs
			}
			if e.IntendedNs != want || e.Outcome != engine.OutcomeOK || e.Status != 200 || e.Order == nil ||
				*e.Order != uint64(e.Buyer)+1 || e.Key != plans[e.Buyer].Key || e.Attempt != 0 || e.DoneNs < e.SentNs {
				t.Errorf("bad entry %+v", e)
			}
		}
		for k, n := range perKind {
			if n != 1 {
				t.Errorf("%s: %d entries, want 1", k, n)
			}
		}
		for r := uint64(1); r <= 110; r++ {
			if !reqs[r] {
				t.Errorf("request id %d missing; ids must be 1..110", r)
			}
		}
		if m := maxLag(res.Ledger); res.MaxLag != m || m <= 0 {
			t.Errorf("MaxLag %s, want the ledger's largest sent-intended %s (> 0)", res.MaxLag, m)
		}
		srv.mu.Lock()
		defer srv.mu.Unlock()
		for _, s := range srv.seen {
			if s.ctype != "application/json" || s.body["sku"] != "sku-0" || s.body["qty"] != float64(1) ||
				s.attempt != "0" || s.key != fmt.Sprintf("b%v-i0", s.body["buyer"]) || s.req == "" {
				t.Errorf("bad request %+v", s)
			}
		}
		return offSchedule(res.Ledger)
	})
}

func TestStalledServerDoesNotDelaySends(t *testing.T) {
	var plans []engine.BuyerPlan
	for i := range uint32(50) {
		plans = append(plans, plan(i, uint64(i)*4*ms))
	}
	srv := newServer(t, func(w http.ResponseWriter, r *http.Request, buyer int) {
		if buyer == 0 { // the first request in the schedule
			time.Sleep(300 * time.Millisecond)
		}
		okHandler(w, r, buyer)
	})
	retryTiming(t, func() []string {
		res, err := Run(context.Background(), plans, cfg(srv.URL), time.Now().Add(50*time.Millisecond), nil)
		if errors.Is(err, ErrBehind) {
			return []string{err.Error()} // the same OS stall, past MaxLag
		}
		if err != nil {
			t.Fatal(err)
		}
		if len(res.Ledger) != 50 {
			t.Fatalf("%d entries, want 50", len(res.Ledger))
		}
		var stalled int
		for _, e := range res.Ledger {
			if e.DoneNs-e.IntendedNs >= 300*ms {
				stalled++
			}
		}
		if stalled != 1 {
			t.Errorf("%d entries with latency >= 300ms, want exactly the stalled first one", stalled)
		}
		if e := byBuyer(res.Ledger, 0)[0]; e.DoneNs-e.IntendedNs < 300*ms {
			t.Errorf("first request latency %s, want >= 300ms (measured from intended)", dur(e.DoneNs-e.IntendedNs))
		}
		return offSchedule(res.Ledger)
	})
}

func byBuyer(l []engine.LedgerEntry, buyer uint32) []engine.LedgerEntry {
	var out []engine.LedgerEntry
	for _, e := range l {
		if e.Buyer == buyer {
			out = append(out, e)
		}
	}
	return out
}

func TestRetriesOnErrorNotOnSoldOut(t *testing.T) {
	var calls [3]atomic.Int32
	srv := newServer(t, func(w http.ResponseWriter, _ *http.Request, buyer int) {
		n := calls[buyer].Add(1)
		switch {
		case buyer == 1 && n == 1:
			respond(w, 503, `{"outcome":"error","code":"40001"}`)
		case buyer == 1:
			respond(w, 200, `{"outcome":"ok","order_id":7}`)
		default:
			respond(w, 409, `{"outcome":"sold_out"}`)
		}
	})
	backoff := []uint64{20 * ms, 40 * ms}
	plans := []engine.BuyerPlan{plan(1, 5*ms, backoff...), plan(2, 10*ms, backoff...)}
	res, err := Run(context.Background(), plans, cfg(srv.URL), time.Now().Add(20*time.Millisecond), nil)
	if err != nil {
		t.Fatal(err)
	}
	b1 := byBuyer(res.Ledger, 1)
	if len(b1) != 2 {
		t.Fatalf("buyer 1: %d entries, want 2: %+v", len(b1), b1)
	}
	if b1[0].Req > b1[1].Req {
		b1[0], b1[1] = b1[1], b1[0]
	}
	e0, e1 := b1[0], b1[1]
	if e0.Outcome != engine.OutcomeError || e0.Code != "40001" || e0.Status != 503 || e0.Kind != engine.KindFirst || e0.Attempt != 0 {
		t.Errorf("buyer 1 first entry %+v", e0)
	}
	if e1.Outcome != engine.OutcomeOK || e1.Kind != engine.KindRetry || e1.Attempt != 1 || e1.Key != e0.Key || *e1.Order != 7 {
		t.Errorf("buyer 1 retry entry %+v", e1)
	}
	if e1.IntendedNs != e0.DoneNs+backoff[0] {
		t.Errorf("retry intended %d, want first done %d + backoff %d", e1.IntendedNs, e0.DoneNs, backoff[0])
	}
	if b2 := byBuyer(res.Ledger, 2); len(b2) != 1 || b2[0].Outcome != engine.OutcomeSoldOut || b2[0].Status != 409 {
		t.Errorf("buyer 2 entries %+v, want one sold_out", b2)
	}
	if res.Planned != 2 || res.Sent != 3 {
		t.Errorf("planned %d sent %d, want 2/3", res.Planned, res.Sent)
	}
	srv.mu.Lock()
	defer srv.mu.Unlock()
	attempts := map[string]bool{}
	for _, s := range srv.seen {
		if s.body["buyer"] == float64(1) {
			attempts[s.attempt] = true
		}
	}
	if !attempts["0"] || !attempts["1"] {
		t.Errorf("buyer 1 X-Attempt headers %v, want 0 and 1", attempts)
	}
}

func TestThrottledRetryWaitsRetryAfter(t *testing.T) {
	var calls [3]atomic.Int32
	srv := newServer(t, func(w http.ResponseWriter, _ *http.Request, buyer int) {
		if calls[buyer].Add(1) > 1 {
			okHandler(w, nil, buyer)
			return
		}
		if buyer == 1 {
			w.Header().Set("Retry-After", "1")
		}
		respond(w, 429, `rate limited`)
	})
	backoff := uint64(20 * ms)
	plans := []engine.BuyerPlan{plan(1, 5*ms, backoff), plan(2, 5*ms, backoff)}
	res, err := Run(context.Background(), plans, cfg(srv.URL), time.Now().Add(20*time.Millisecond), nil)
	if err != nil {
		t.Fatal(err)
	}
	for buyer, wait := range map[uint32]uint64{1: uint64(time.Second), 2: backoff} {
		b := byBuyer(res.Ledger, buyer)
		if len(b) != 2 {
			t.Fatalf("buyer %d: %d entries, want 2: %+v", buyer, len(b), b)
		}
		first, retry := b[0], b[1]
		if first.Req > retry.Req {
			first, retry = retry, first
		}
		if retry.Kind != engine.KindRetry || retry.IntendedNs != first.DoneNs+wait {
			t.Errorf("buyer %d retry %+v, want intended first done %d + %d", buyer, retry, first.DoneNs, wait)
		}
	}
}

func TestDoubleClickUsesSameKeyAndNeverRetries(t *testing.T) {
	srv := newServer(t, func(w http.ResponseWriter, _ *http.Request, _ int) {
		respond(w, 503, `{"outcome":"error","code":"timeout"}`)
	})
	p := plan(3, 5*ms, 10*ms)
	dc := 8 * ms
	p.DoubleClickNs = &dc
	res, err := Run(context.Background(), []engine.BuyerPlan{p}, cfg(srv.URL), time.Now().Add(20*time.Millisecond), nil)
	if err != nil {
		t.Fatal(err)
	}
	kinds := map[string]int{}
	for _, e := range res.Ledger {
		kinds[e.Kind]++
		if e.Key != "b3-i0" {
			t.Errorf("entry key %q, want b3-i0", e.Key)
		}
		if e.Kind == engine.KindDoubleClick && (e.IntendedNs != dc || e.Attempt != 0 || e.Outcome != engine.OutcomeError) {
			t.Errorf("double click entry %+v", e)
		}
	}
	// the first request retries once (one backoff); the double click is sent once and never retried
	if kinds[engine.KindFirst] != 1 || kinds[engine.KindRetry] != 1 || kinds[engine.KindDoubleClick] != 1 || len(res.Ledger) != 3 {
		t.Errorf("kinds %v, want first 1, retry 1, double_click 1", kinds)
	}
	srv.mu.Lock()
	defer srv.mu.Unlock()
	reqIDs := map[string]bool{}
	for _, s := range srv.seen {
		if s.key != "b3-i0" {
			t.Errorf("server saw key %q, want b3-i0", s.key)
		}
		reqIDs[s.req] = true
	}
	if len(srv.seen) != 3 || len(reqIDs) != 3 {
		t.Errorf("server saw %d requests with %d distinct ids, want 3/3", len(srv.seen), len(reqIDs))
	}
}

func TestFailsWhenBehind(t *testing.T) {
	srv := newServer(t, okHandler)
	_, err := Run(context.Background(), []engine.BuyerPlan{plan(0, 0)}, cfg(srv.URL), time.Now().Add(-time.Second), nil)
	if !errors.Is(err, ErrBehind) {
		t.Fatalf("err %v, want ErrBehind", err)
	}
	if msg := err.Error(); !strings.Contains(msg, "request 1 late by 1") || !strings.Contains(msg, "(limit 50ms)") {
		t.Errorf("message %q must name the request, its lag and the limit", msg)
	}
	srv.mu.Lock()
	defer srv.mu.Unlock()
	if len(srv.seen) != 0 {
		t.Errorf("a late request was sent anyway")
	}
}

func TestOverloadIsAnErrorNotADrop(t *testing.T) {
	srv := newServer(t, hang)
	var plans []engine.BuyerPlan
	for i := range uint32(20) {
		plans = append(plans, plan(i, uint64(i)*2*ms))
	}
	c := cfg(srv.URL)
	c.MaxInFlight = 10
	c.ClientTimeout = 0 // no client timeout: requests pile up
	start := time.Now()
	_, err := Run(context.Background(), plans, c, time.Now().Add(20*time.Millisecond), nil)
	if !errors.Is(err, ErrOverload) {
		t.Fatalf("err %v, want ErrOverload", err)
	}
	if time.Since(start) > 2*time.Second {
		t.Errorf("Run took %s; an overload must cancel the hanging requests", time.Since(start))
	}
}

func TestClientTimeoutRecorded(t *testing.T) {
	srv := newServer(t, hang)
	c := cfg(srv.URL)
	c.ClientTimeout = 100 * time.Millisecond
	res, err := Run(context.Background(), []engine.BuyerPlan{plan(0, 5*ms)}, c, time.Now().Add(20*time.Millisecond), nil)
	if err != nil {
		t.Fatal(err)
	}
	if len(res.Ledger) != 1 {
		t.Fatalf("%d entries, want 1", len(res.Ledger))
	}
	e := res.Ledger[0]
	if e.Outcome != engine.OutcomeTimeout || e.Code != "client_timeout" || e.Status != 0 || e.Order != nil {
		t.Errorf("entry %+v, want outcome timeout, code client_timeout", e)
	}
	if d := dur(e.DoneNs - e.SentNs); d < 100*time.Millisecond || d > 500*time.Millisecond {
		t.Errorf("done-sent %s, want about the 100ms client timeout", d)
	}
}

func TestSkipsAttemptsAfterEnd(t *testing.T) {
	srv := newServer(t, func(w http.ResponseWriter, _ *http.Request, _ int) {
		respond(w, 503, `{"outcome":"error"}`)
	})
	c := cfg(srv.URL)
	c.End = 50 * time.Millisecond
	// sent at 10 ms, fails fast; the retry is intended at done + 70 ms ≈ 80 ms, after End
	res, err := Run(context.Background(), []engine.BuyerPlan{plan(0, 10*ms, 70*ms)}, c, time.Now().Add(20*time.Millisecond), nil)
	if err != nil {
		t.Fatal(err)
	}
	if len(res.Ledger) != 1 || res.Sent != 1 || res.SkippedAfterEnd != 1 || res.Planned != 1 {
		t.Fatalf("entries %d sent %d skipped %d planned %d, want 1/1/1/1", len(res.Ledger), res.Sent, res.SkippedAfterEnd, res.Planned)
	}
	if e := res.Ledger[0]; e.Outcome != engine.OutcomeError || e.Code != "http_503" {
		t.Errorf("entry %+v, want error http_503", e)
	}
}

func TestRejectsBadTarget(t *testing.T) {
	for _, target := range []string{"", "127.0.0.1:8080", "ftp://127.0.0.1", "http://", "http://[::1"} {
		if _, err := Run(context.Background(), []engine.BuyerPlan{plan(0, 0)}, cfg(target), time.Now(), nil); err == nil {
			t.Errorf("target %q accepted", target)
		}
	}
}

// timeoutErr is a transport error that reports a timeout, as net/http's client timeout does.
type timeoutErr struct{}

func (timeoutErr) Error() string   { return "i/o timeout" }
func (timeoutErr) Timeout() bool   { return true }
func (timeoutErr) Temporary() bool { return true }

func TestClassify(t *testing.T) {
	post := func(err error) error { return &url.Error{Op: "Post", URL: "http://127.0.0.1/checkout", Err: err} }
	cases := []struct {
		status        int
		body          string
		err           error
		outcome, code string
	}{
		{200, `{"outcome":"ok","order_id":3}`, nil, "ok", ""},
		{202, `{"outcome":"pending","order_id":3}`, nil, "pending", ""},
		{202, `{"outcome":"ok"}`, nil, "error", "unexpected_202"},
		{409, `{"outcome":"sold_out"}`, nil, "sold_out", ""},
		{409, `{"outcome":"limit_exceeded"}`, nil, "limit_exceeded", ""},
		{409, `{"outcome":"limit_exceeded","code":"unique_violation"}`, nil, "limit_exceeded", "unique_violation"},
		{402, `{"outcome":"payment_failed","order_id":4}`, nil, "payment_failed", ""},
		{503, `{"outcome":"error","code":"conflict"}`, nil, "error", "conflict"},
		{503, `{"outcome":"error","code":"idempotency_owner_failed"}`, nil, "error", "idempotency_owner_failed"},
		{503, `{"outcome":"error"}`, nil, "error", "http_503"},
		{502, `<html>bad gateway</html>`, nil, "error", "http_502"},
		{500, ``, nil, "error", "http_500"},
		{0, ``, post(timeoutErr{}), "timeout", "client_timeout"},
		{0, ``, post(context.DeadlineExceeded), "timeout", "client_timeout"},
		{0, ``, post(syscall.ECONNREFUSED), "error", "connection"},
		{0, ``, errors.New("unexpected EOF"), "error", "connection"},
		{200, `{"outcome":"sold_out"}`, nil, "error", "unexpected_200"},
		{200, `not json`, nil, "error", "unexpected_200"},
		{409, `{"outcome":"ok"}`, nil, "error", "unexpected_409"},
		{404, `not found`, nil, "error", "unexpected_404"},
		{429, ``, nil, "error", "unexpected_429"},
		{403, `{"outcome":"blocked"}`, nil, "blocked", ""},
		{403, `<html>403 Forbidden</html>`, nil, "blocked", ""},
	}
	for _, c := range cases {
		t.Run(strconv.Itoa(c.status)+" "+c.body, func(t *testing.T) {
			o, code := Classify(c.status, []byte(c.body), c.err)
			if o != c.outcome || code != c.code {
				t.Errorf("Classify(%d, %q, %v) = %q, %q; want %q, %q", c.status, c.body, c.err, o, code, c.outcome, c.code)
			}
		})
	}
}
