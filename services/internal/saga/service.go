package saga

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/url"
	"slices"
	"time"

	"go.temporal.io/sdk/client"
	"go.temporal.io/sdk/temporal"

	"github.com/chinmay29hub/failcraft/services/internal/svc"
)

// Config is FAILCRAFT_CONFIG of the saga service: the Temporal server, the worker's activity slots, the Pay
// retry policy and the payment box Pay calls.
type Config struct {
	BoxID    string `json:"box_id"`
	Temporal struct {
		Address   string `json:"address"`
		Namespace string `json:"namespace"`
	} `json:"temporal"`
	Slots int `json:"slots"`
	// Limited is set when the design caps the slots: only then the worker reports task_queue_backlog and activity_slots_busy.
	Limited bool `json:"limited,omitempty"`
	Retry   struct {
		MaxAttempts uint32  `json:"max_attempts"`
		Backoff     Backoff `json:"backoff"`
	} `json:"retry"`
	Payment struct {
		URL       string `json:"url"`
		TimeoutMS uint32 `json:"timeout_ms"`
		Capture   string `json:"capture,omitempty"` // immediate | delayed
	} `json:"payment"`
}

func ParseConfig(raw []byte) (Config, error) {
	var c Config
	dec := json.NewDecoder(bytes.NewReader(raw))
	dec.DisallowUnknownFields()
	if err := dec.Decode(&c); err != nil {
		return Config{}, fmt.Errorf("saga config: %w", err)
	}
	u, err := url.Parse(c.Payment.URL)
	switch {
	case c.BoxID == "":
		return Config{}, errors.New("saga config: box_id is required")
	case c.Temporal.Address == "" || c.Temporal.Namespace == "":
		return Config{}, errors.New("saga config: temporal address and namespace are required")
	case c.Slots < 1:
		return Config{}, errors.New("saga config: slots must be > 0")
	case err != nil || (u.Scheme != "http" && u.Scheme != "https") || u.Host == "":
		return Config{}, fmt.Errorf("saga config: payment url %q must be an http(s) URL", c.Payment.URL)
	case c.Payment.TimeoutMS == 0:
		return Config{}, errors.New("saga config: payment timeout_ms must be > 0")
	case c.Retry.MaxAttempts == 0:
		return Config{}, errors.New("saga config: retry max_attempts must be > 0")
	}
	if _, err := NewPolicy(c.Retry.MaxAttempts, c.Retry.Backoff); err != nil {
		return Config{}, fmt.Errorf("saga config: %w", err)
	}
	return c, nil
}

// New dials Temporal, starts the worker and returns the admin handler (metrics, readiness) and its cleanup.
func New(cfg Config) (http.Handler, func(), error) {
	policy, _ := NewPolicy(cfg.Retry.MaxAttempts, cfg.Retry.Backoff) // ParseConfig checked it
	c, err := client.Dial(client.Options{HostPort: cfg.Temporal.Address, Namespace: cfg.Temporal.Namespace})
	if err != nil {
		return nil, nil, fmt.Errorf("dial temporal %s: %w", cfg.Temporal.Address, err)
	}
	m := svc.NewMetrics()
	impl := NewImpl(cfg, m, nil)
	if cfg.Limited {
		impl.OnBusy = func(n int64) { m.SetGauge(svc.MetricID("activity_slots_busy", "box", cfg.BoxID), float64(n)) }
	}
	w := NewWorker(c, cfg.Slots, policy, impl)
	if err := w.Start(); err != nil {
		c.Close()
		return nil, nil, fmt.Errorf("start worker: %w", err)
	}
	stopBacklog := func() {}
	if cfg.Limited {
		stopBacklog = pollBacklog(c, m, svc.MetricID("task_queue_backlog", "box", cfg.BoxID))
	}
	mux := http.NewServeMux()
	svc.MountAdmin(mux, m, func(ctx context.Context) error {
		_, err := c.CheckHealth(ctx, &client.CheckHealthRequest{})
		return err
	})
	mux.HandleFunc("POST /admin/start", func(rw http.ResponseWriter, _ *http.Request) { rw.WriteHeader(http.StatusNoContent) }) // the worker polls from boot
	mux.HandleFunc("GET /admin/state", func(rw http.ResponseWriter, _ *http.Request) {
		svc.WriteJSON(rw, http.StatusOK, map[string]int64{"pending": impl.pending()})
	})
	mux.HandleFunc("POST /admin/reset", func(rw http.ResponseWriter, r *http.Request) {
		var body struct { // the job reset body; the saga keeps neither field
			Seed            uint64 `json:"seed"`
			PaymentWindowMS uint64 `json:"payment_window_ms"`
		}
		if err := svc.DecodeJSON(rw, r, &body); err != nil {
			svc.WriteJSON(rw, http.StatusBadRequest, map[string]string{"error": "invalid saga reset"})
			return
		}
		m.Reset()
		rw.WriteHeader(http.StatusNoContent)
	})
	return mux, func() { stopBacklog(); w.Stop(); c.Close() }, nil
}

// NewImpl wires the activities to HTTP: Pay to the payment provider, Confirm and Cancel to the checkout in
// Input.Callback. hc nil makes a client whose timeout is the payment box's timeout_ms.
func NewImpl(cfg Config, m *svc.Metrics, hc *http.Client) *Impl {
	if hc == nil {
		t := http.DefaultTransport.(*http.Transport).Clone()
		t.MaxIdleConnsPerHost = cfg.Slots
		hc = &http.Client{Transport: t, Timeout: time.Duration(cfg.Payment.TimeoutMS) * time.Millisecond}
	}
	retries, comps := svc.MetricID("retries_total", "box", cfg.BoxID), svc.MetricID("compensations_total", "box", cfg.BoxID)
	post := func(ctx context.Context, rawURL, key string, body any) (int, []byte, error) {
		b, _ := json.Marshal(body) // flat values cannot fail
		req, err := http.NewRequestWithContext(ctx, http.MethodPost, rawURL, bytes.NewReader(b))
		if err != nil {
			return 0, nil, err
		}
		req.Header.Set("Content-Type", "application/json")
		if key != "" {
			req.Header.Set("Idempotency-Key", key)
		}
		resp, err := hc.Do(req)
		if err != nil {
			return 0, nil, err
		}
		defer func() { _ = resp.Body.Close() }()
		raw, err := io.ReadAll(io.LimitReader(resp.Body, 64<<10))
		return resp.StatusCode, raw, err
	}
	return &Impl{
		OnRetry:      func() { m.Inc(retries, 1) },
		OnCompensate: func() { m.Inc(comps, 1) },
		PayFn: func(ctx context.Context, in Input) (PayResult, error) {
			method := ""
			if cfg.Payment.Capture == "delayed" {
				method = "manual"
			}
			status, raw, err := post(ctx, cfg.Payment.URL+"/v1/payments", fmt.Sprintf("order-%d", in.Order), struct {
				Order         uint64 `json:"order"`
				Buyer         uint32 `json:"buyer"`
				Amount        uint64 `json:"amount"`
				CaptureMethod string `json:"capture_method,omitempty"`
			}{in.Order, in.Buyer, uint64(in.Amount), method}) //nolint:gosec // amount is qty*100
			switch {
			case err != nil && transportTimeout(err):
				return PayResult{}, temporal.NewApplicationErrorWithCause("payment timed out", ErrTimeout, err)
			case err != nil:
				return PayResult{}, temporal.NewApplicationErrorWithCause("payment call failed", ErrProvider, err)
			case status == http.StatusInternalServerError || status == http.StatusTooManyRequests:
				return PayResult{}, temporal.NewApplicationError(fmt.Sprintf("payment: status %d", status), ErrProvider)
			case status == http.StatusPaymentRequired:
				return PayResult{}, temporal.NewNonRetryableApplicationError("payment declined", ErrDeclined, nil)
			case status == http.StatusConflict: // the same key is still in flight: the outcome is unknown
				return PayResult{}, temporal.NewNonRetryableApplicationError("payment in flight", ErrInFlight, nil)
			case status != http.StatusOK && status != http.StatusAccepted:
				return PayResult{}, temporal.NewNonRetryableApplicationError(fmt.Sprintf("payment: status %d", status), ErrBadReply, nil)
			}
			var p PayResult
			if json.Unmarshal(raw, &p) != nil || p.ID == "" || !slices.Contains([]string{"captured", "authorized", "pending"}, p.Status) {
				return PayResult{}, temporal.NewNonRetryableApplicationError(fmt.Sprintf("payment: bad %d reply", status), ErrBadReply, nil)
			}
			return p, nil
		},
		ConfirmFn: func(ctx context.Context, in Input, p PayResult) (bool, error) {
			status, raw, err := post(ctx, in.Callback+"/internal/saga/confirm", "", map[string]any{"order": in.Order, "payment_id": p.ID})
			if err = callErr(err, status); err != nil {
				return false, fmt.Errorf("confirm order %d: %w", in.Order, err)
			}
			var out struct{ Confirmed bool }
			if err := json.Unmarshal(raw, &out); err != nil {
				return false, fmt.Errorf("confirm order %d: %w", in.Order, err)
			}
			return out.Confirmed, nil
		},
		CancelFn: func(ctx context.Context, in Input) error {
			status, _, err := post(ctx, in.Callback+"/internal/saga/cancel", "", map[string]any{"order": in.Order})
			if err = callErr(err, status); err != nil {
				return fmt.Errorf("cancel order %d: %w", in.Order, err)
			}
			return nil
		},
	}
}

// callErr is the error of a callback that did not answer 200, nil otherwise.
func callErr(err error, status int) error {
	if err == nil && status != http.StatusOK {
		return fmt.Errorf("status %d", status)
	}
	return err
}

func transportTimeout(err error) bool {
	var ne net.Error
	return errors.Is(err, context.DeadlineExceeded) || (errors.As(err, &ne) && ne.Timeout())
}

// pollBacklog samples the activity task queue's approximate backlog (tasks waiting for a free slot) into a gauge.
func pollBacklog(c client.Client, m *svc.Metrics, id string) (stop func()) {
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan struct{})
	go func() {
		defer close(done)
		for t := time.NewTicker(200 * time.Millisecond); ; {
			select {
			case <-ctx.Done():
				return
			case <-t.C:
			}
			d, err := c.DescribeTaskQueueEnhanced(ctx, client.DescribeTaskQueueEnhancedOptions{
				TaskQueue: TaskQueue, ReportStats: true, TaskQueueTypes: []client.TaskQueueType{client.TaskQueueTypeActivity},
			})
			if err != nil {
				continue // a missed sample keeps the last value
			}
			var n int64
			for _, v := range d.VersionsInfo { //nolint:staticcheck // SA1019: deprecated SDK field; move to VersioningInfo with the next Temporal SDK upgrade
				for _, ti := range v.TypesInfo {
					if ti.Stats != nil {
						n += ti.Stats.ApproximateBacklogCount
					}
				}
			}
			m.SetGauge(id, float64(n))
		}
	}()
	return func() { cancel(); <-done }
}
