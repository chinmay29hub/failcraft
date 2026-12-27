package saga

import (
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"net/http/httptest"
	"sync/atomic"
	"testing"
	"time"

	"github.com/stretchr/testify/mock"
	"go.temporal.io/api/serviceerror"
	"go.temporal.io/sdk/client"
	"go.temporal.io/sdk/mocks"
	"go.temporal.io/sdk/temporal"
	"go.temporal.io/sdk/testsuite"

	"github.com/chinmay29hub/failcraft/services/internal/svc"
)

func env(a *Impl, p Policy) *testsuite.TestWorkflowEnvironment {
	var s testsuite.WorkflowTestSuite
	e := s.NewTestWorkflowEnvironment()
	e.RegisterWorkflowWithOptions(OrderSaga(p), workflowName)
	e.RegisterActivity(a)
	return e
}

var fast = Policy{MaxAttempts: 5, Initial: time.Millisecond, Coefficient: 1}

func run(t *testing.T, a *Impl, p Policy, in Input) Result {
	t.Helper()
	e := env(a, p)
	e.ExecuteWorkflow("OrderSaga", in)
	if err := e.GetWorkflowError(); err != nil {
		t.Fatal(err)
	}
	var r Result
	if err := e.GetWorkflowResult(&r); err != nil {
		t.Fatal(err)
	}
	return r
}

func TestOrderSagaCompensatesAfterRetriesExhausted(t *testing.T) {
	var pays, cancels, confirms, retries, comps int
	a := &Impl{
		PayFn: func(context.Context, Input) (PayResult, error) {
			pays++
			return PayResult{}, errors.New("provider down")
		},
		ConfirmFn:    func(context.Context, Input, PayResult) (bool, error) { confirms++; return true, nil },
		CancelFn:     func(context.Context, Input) error { cancels++; return nil },
		OnRetry:      func() { retries++ },
		OnCompensate: func() { comps++ },
	}
	r := run(t, a, fast, Input{Key: "k"})
	if r.Status != Cancelled || pays != 5 || cancels != 1 || confirms != 0 || retries != 4 || comps != 1 {
		t.Errorf("status %q pays %d cancels %d confirms %d retries %d comps %d", r.Status, pays, cancels, confirms, retries, comps)
	}
}

func TestOrderSagaConfirmsOnPay(t *testing.T) {
	var confirms int
	a := &Impl{
		PayFn:     func(context.Context, Input) (PayResult, error) { return PayResult{ID: "p1", Status: "authorized"}, nil },
		ConfirmFn: func(_ context.Context, _ Input, p PayResult) (bool, error) { confirms++; return p.ID == "p1", nil },
		CancelFn:  func(context.Context, Input) error { t.Error("cancel"); return nil },
	}
	r := run(t, a, fast, Input{Key: "k"})
	if r.Status != Confirmed || confirms != 1 || r.PaymentID != "p1" || r.PayStatus != "authorized" || !r.Confirmed {
		t.Errorf("%+v confirms %d", r, confirms)
	}
}

func TestOrderSagaRetriesThenConfirms(t *testing.T) {
	var pays int
	a := &Impl{
		PayFn: func(context.Context, Input) (PayResult, error) {
			if pays++; pays < 3 {
				return PayResult{}, temporal.NewApplicationError("500", ErrProvider)
			}
			return PayResult{ID: "p", Status: "captured"}, nil
		},
		ConfirmFn: func(context.Context, Input, PayResult) (bool, error) { return true, nil },
		CancelFn:  func(context.Context, Input) error { t.Error("cancel"); return nil },
	}
	if r := run(t, a, fast, Input{}); r.Status != Confirmed || pays != 3 {
		t.Errorf("%+v pays %d", r, pays)
	}
}

func TestOrderSagaDeclineIsFinalAndCancels(t *testing.T) {
	var pays, cancels int
	a := &Impl{
		PayFn: func(context.Context, Input) (PayResult, error) {
			pays++
			return PayResult{}, temporal.NewNonRetryableApplicationError("402", ErrDeclined, nil)
		},
		ConfirmFn: func(context.Context, Input, PayResult) (bool, error) { t.Error("confirm"); return true, nil },
		CancelFn:  func(context.Context, Input) error { cancels++; return nil },
	}
	if r := run(t, a, fast, Input{}); r.Status != Cancelled || pays != 1 || cancels != 1 {
		t.Errorf("%+v pays %d cancels %d", r, pays, cancels)
	}
}

func TestOrderSagaPendingSkipsConfirm(t *testing.T) {
	a := &Impl{
		PayFn:     func(context.Context, Input) (PayResult, error) { return PayResult{ID: "p", Status: "pending"}, nil },
		ConfirmFn: func(context.Context, Input, PayResult) (bool, error) { t.Error("confirm"); return true, nil },
		CancelFn:  func(context.Context, Input) error { t.Error("cancel"); return nil },
	}
	if r := run(t, a, fast, Input{}); r.Status != Pending || r.PaymentID != "p" {
		t.Errorf("%+v", r)
	}
}

func TestOrderSagaFinalTimeoutUnderExpiryStaysPending(t *testing.T) {
	a := &Impl{
		PayFn: func(context.Context, Input) (PayResult, error) {
			return PayResult{}, temporal.NewApplicationError("slow", ErrTimeout)
		},
		ConfirmFn: func(context.Context, Input, PayResult) (bool, error) { t.Error("confirm"); return true, nil },
		CancelFn:  func(context.Context, Input) error { t.Error("cancel"); return nil },
	}
	if r := run(t, a, Policy{MaxAttempts: 2, Initial: time.Millisecond, Coefficient: 1}, Input{Expiry: true}); r.Status != Pending || r.PaymentID != "" {
		t.Errorf("%+v", r)
	}
}

func TestOrderSagaConfirmAndCancelRetryUntilTheyLand(t *testing.T) {
	var cancels int
	a := &Impl{
		PayFn:     func(context.Context, Input) (PayResult, error) { return PayResult{}, errors.New("down") },
		ConfirmFn: func(context.Context, Input, PayResult) (bool, error) { return true, nil },
		CancelFn: func(context.Context, Input) error {
			if cancels++; cancels < 4 {
				return errors.New("checkout down")
			}
			return nil
		},
	}
	if r := run(t, a, Policy{MaxAttempts: 1, Initial: time.Millisecond, Coefficient: 1}, Input{}); r.Status != Cancelled || cancels != 4 {
		t.Errorf("%+v cancels %d", r, cancels)
	}
}

func TestNewPolicy(t *testing.T) {
	for _, tc := range []struct {
		name string
		b    Backoff
		want Policy
	}{
		{"none", Backoff{Kind: "none"}, Policy{3, time.Millisecond, 1, 0}},
		{"fixed", Backoff{Kind: "fixed", MS: 50}, Policy{3, 50 * time.Millisecond, 1, 0}},
		{"exponential", Backoff{Kind: "exponential", BaseMS: 50, CapMS: 500}, Policy{3, 50 * time.Millisecond, 2, 500 * time.Millisecond}},
	} {
		if got, err := NewPolicy(3, tc.b); err != nil || got != tc.want {
			t.Errorf("%s: %+v, %v", tc.name, got, err)
		}
	}
	if _, err := NewPolicy(3, Backoff{Kind: "full_jitter"}); err == nil {
		t.Error("jitter must be rejected")
	}
}

func TestPayFnMapsProviderReplies(t *testing.T) {
	var status atomic.Int32
	prov := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Header.Get("Idempotency-Key") != "order-7" {
			t.Errorf("key %q", r.Header.Get("Idempotency-Key"))
		}
		w.WriteHeader(int(status.Load()))
		_, _ = w.Write([]byte(`{"id":"pay_1","status":"captured"}`))
	}))
	defer prov.Close()
	var cfg Config
	cfg.BoxID, cfg.Slots, cfg.Payment.URL, cfg.Payment.TimeoutMS = "saga", 1, prov.URL, 1000
	a := NewImpl(cfg, svc.NewMetrics(), nil)
	for code, want := range map[int32]string{500: ErrProvider, 429: ErrProvider, 402: ErrDeclined, 409: ErrInFlight, 418: ErrBadReply, 200: ""} {
		status.Store(code)
		p, err := a.PayFn(context.Background(), Input{Order: 7})
		var app *temporal.ApplicationError
		got := ""
		if errors.As(err, &app) {
			got = app.Type()
		}
		if got != want || (want == "" && (err != nil || p.ID != "pay_1")) {
			t.Errorf("status %d: type %q err %v, want %q", code, got, err, want)
		}
	}
	prov.Close() // a dropped connection is a provider error, retried
	if _, err := a.PayFn(context.Background(), Input{Order: 7}); !errors.As(err, new(*temporal.ApplicationError)) {
		t.Errorf("got %v", err)
	}
}

func TestPayFnTimeoutIsTyped(t *testing.T) {
	release := make(chan struct{})
	prov := httptest.NewServer(http.HandlerFunc(func(http.ResponseWriter, *http.Request) { <-release }))
	defer prov.Close()
	defer close(release) // runs first: Close waits for the handler
	var cfg Config
	cfg.BoxID, cfg.Slots, cfg.Payment.URL, cfg.Payment.TimeoutMS = "saga", 1, prov.URL, 30
	_, err := NewImpl(cfg, svc.NewMetrics(), nil).PayFn(context.Background(), Input{})
	var app *temporal.ApplicationError
	if !errors.As(err, &app) || app.Type() != ErrTimeout {
		t.Errorf("got %v", err)
	}
}

func TestCallbacksAndMetrics(t *testing.T) {
	var got []string
	cb := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		got = append(got, r.URL.Path)
		_ = json.NewEncoder(w).Encode(map[string]bool{"confirmed": true})
	}))
	defer cb.Close()
	var cfg Config
	cfg.BoxID, cfg.Slots, cfg.Payment.URL, cfg.Payment.TimeoutMS = "saga", 1, "http://x", 1000
	m := svc.NewMetrics()
	a := NewImpl(cfg, m, nil)
	in := Input{Order: 3, Callback: cb.URL}
	if ok, err := a.ConfirmFn(context.Background(), in, PayResult{ID: "p"}); err != nil || !ok {
		t.Fatal(ok, err)
	}
	if err := a.CancelFn(context.Background(), in); err != nil {
		t.Fatal(err)
	}
	if len(got) != 2 || got[0] != "/internal/saga/confirm" || got[1] != "/internal/saga/cancel" {
		t.Errorf("paths %v", got)
	}
	a.OnRetry()
	a.OnCompensate()
	d := m.Drain()
	if d.Counters[`retries_total{box="saga"}`] != 1 || d.Counters[`compensations_total{box="saga"}`] != 1 {
		t.Errorf("counters %v", d.Counters)
	}
	cb.Close()
	if err := a.CancelFn(context.Background(), in); err == nil {
		t.Error("a dead checkout must fail Cancel so Temporal retries it")
	}
}

func TestParseConfig(t *testing.T) {
	ok := `{"box_id":"saga","temporal":{"address":"t:7233","namespace":"failcraft"},"slots":4,
	"retry":{"max_attempts":3,"backoff":{"kind":"fixed","ms":50}},"payment":{"url":"http://p:1","timeout_ms":2000}}`
	if _, err := ParseConfig([]byte(ok)); err != nil {
		t.Fatal(err)
	}
	for _, bad := range []string{
		`{}`, `{"x":1}`,
		`{"box_id":"s","temporal":{"address":"t","namespace":"n"},"slots":0,"retry":{"max_attempts":1,"backoff":{"kind":"none"}},"payment":{"url":"http://p","timeout_ms":1}}`,
		`{"box_id":"s","temporal":{"address":"t","namespace":"n"},"slots":1,"retry":{"max_attempts":1,"backoff":{"kind":"full_jitter"}},"payment":{"url":"http://p","timeout_ms":1}}`,
		`{"box_id":"s","temporal":{"address":"t","namespace":"n"},"slots":1,"retry":{"max_attempts":1,"backoff":{"kind":"none"}},"payment":{"url":"ftp://p","timeout_ms":1}}`,
	} {
		if _, err := ParseConfig([]byte(bad)); err == nil {
			t.Errorf("accepted %s", bad)
		}
	}
}

func TestOrderSagaIsIdempotentPerKey(t *testing.T) {
	c := &mocks.Client{}
	r := &mocks.WorkflowRun{}
	c.On("ExecuteWorkflow", mock.Anything, mock.MatchedBy(func(o client.StartWorkflowOptions) bool { return o.ID == "key-1" }), "OrderSaga", mock.Anything).
		Return(nil, serviceerror.NewWorkflowExecutionAlreadyStarted("", "", ""))
	c.On("GetWorkflow", mock.Anything, "key-1", "").Return(r)
	got, err := Start(context.Background(), c, Input{Key: "key-1"})
	if err != nil || got != r {
		t.Fatalf("got %v, %v", got, err)
	}
}

func TestPayReportsHowManyAttemptsRun(t *testing.T) {
	var seen []int64
	a := &Impl{
		PayFn:  func(context.Context, Input) (PayResult, error) { return PayResult{}, nil },
		OnBusy: func(n int64) { seen = append(seen, n) },
	}
	if _, err := a.Pay(t.Context(), Input{}); err != nil {
		t.Fatal(err)
	}
	if len(seen) != 2 || seen[0] != 1 || seen[1] != 0 {
		t.Fatalf("busy = %v, want [1 0]", seen)
	}
}
