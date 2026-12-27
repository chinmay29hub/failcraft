// Package saga is the order saga on Temporal: Pay (retried) then Confirm, or Cancel after the retries run out.
package saga

import (
	"errors"
	"time"

	"go.temporal.io/sdk/temporal"
	"go.temporal.io/sdk/workflow"
)

const (
	TaskQueue = "failcraft-order-saga"
	Namespace = "failcraft"

	Confirmed = "confirmed"
	Cancelled = "cancelled"
	Pending   = "pending" // the buyer is answered pending: the provider said pending, or the final try timed out under reservation expiry

	// Pay's error types: the first two are retried, the rest end the retries.
	ErrTimeout  = "timeout"
	ErrProvider = "provider" // a 500, a 429 or a dropped connection
	ErrDeclined = "declined" // 402
	ErrInFlight = "in_flight"
	ErrBadReply = "bad_reply"
)

type Input struct {
	Key        string `json:"key"` // the workflow ID: the idempotency key scoped by run and order
	Order      uint64 `json:"order"`
	Buyer      uint32 `json:"buyer"`
	SKU        string `json:"sku"`
	Qty        uint32 `json:"qty"`
	Amount     int64  `json:"amount"`
	Callback   string `json:"callback"` // the checkout replica that confirms and cancels the order
	PayTimeout int64  `json:"pay_ms"`   // Pay's StartToCloseTimeout: the payment box's timeout_ms, capped by the payment window
	Expiry     bool   `json:"expiry"`   // reservation_expiry is on: a final timeout leaves the order pending
}

// PayResult is a provider reply that moved money or may still: Status captured | authorized | pending.
type PayResult struct{ ID, Status string }

type Result struct {
	Status    string `json:"status"`
	PaymentID string `json:"payment_id,omitempty"`
	PayStatus string `json:"pay_status,omitempty"`
	Confirmed bool   `json:"confirmed,omitempty"` // Confirm moved the order out of pending (false: it had expired)
}

var workflowName = workflow.RegisterOptions{Name: "OrderSaga"}

// Policy is the Pay retry policy: temporal.RetryPolicy's fields, from the saga box's retry.
type Policy struct {
	MaxAttempts int32
	Initial     time.Duration
	Coefficient float64
	Max         time.Duration // 0 = no cap
}

// Backoff mirrors the design's backoff kinds (Temporal has no jitter).
type Backoff struct {
	Kind   string `json:"kind"` // none | fixed | exponential
	MS     uint32 `json:"ms,omitempty"`
	BaseMS uint32 `json:"base_ms,omitempty"`
	CapMS  uint32 `json:"cap_ms,omitempty"`
}

// NewPolicy maps retry {max_attempts, backoff} onto Temporal's retry policy.
func NewPolicy(maxAttempts uint32, b Backoff) (Policy, error) {
	p := Policy{MaxAttempts: int32(max(1, min(maxAttempts, 1<<30))), Initial: time.Millisecond, Coefficient: 1} //nolint:gosec // bounded
	ms := func(n uint32) time.Duration { return time.Duration(max(n, 1)) * time.Millisecond }
	switch b.Kind {
	case "none":
	case "fixed":
		p.Initial = ms(b.MS)
	case "exponential":
		p.Initial, p.Coefficient, p.Max = ms(b.BaseMS), 2, max(ms(b.CapMS), ms(b.BaseMS))
	default:
		return Policy{}, errors.New("saga retry backoff must be none, fixed or exponential, not " + b.Kind)
	}
	return p, nil
}

// OrderSaga returns a func so the Pay retry policy comes from config rather than a constant.
func OrderSaga(p Policy) func(workflow.Context, Input) (Result, error) {
	return func(ctx workflow.Context, in Input) (Result, error) {
		timeout := 10 * time.Second
		if in.PayTimeout > 0 {
			timeout = time.Duration(in.PayTimeout) * time.Millisecond
		}
		pay := workflow.WithActivityOptions(ctx, workflow.ActivityOptions{
			StartToCloseTimeout: timeout,
			RetryPolicy: &temporal.RetryPolicy{
				MaximumAttempts: p.MaxAttempts, InitialInterval: p.Initial, BackoffCoefficient: p.Coefficient, MaximumInterval: p.Max,
				NonRetryableErrorTypes: []string{ErrDeclined, ErrInFlight, ErrBadReply},
			},
		})
		// Confirm and Cancel must land: they retry until they do.
		fin := workflow.WithActivityOptions(ctx, workflow.ActivityOptions{StartToCloseTimeout: 10 * time.Second})
		var a Impl
		var paid PayResult
		if err := workflow.ExecuteActivity(pay, a.Pay, in).Get(pay, &paid); err != nil {
			if in.Expiry && timedOut(err) {
				return Result{Status: Pending}, nil
			}
			if cerr := workflow.ExecuteActivity(fin, a.Cancel, in).Get(fin, nil); cerr != nil {
				return Result{}, errors.Join(err, cerr)
			}
			return Result{Status: Cancelled}, nil
		}
		if paid.Status == "pending" { // the status check settles it later
			return Result{Status: Pending, PaymentID: paid.ID, PayStatus: paid.Status}, nil
		}
		var confirmed bool
		if err := workflow.ExecuteActivity(fin, a.Confirm, in, paid).Get(fin, &confirmed); err != nil {
			return Result{}, err
		}
		return Result{Status: Confirmed, PaymentID: paid.ID, PayStatus: paid.Status, Confirmed: confirmed}, nil
	}
}

// timedOut reports whether Pay's last try ended in a timeout: the provider's or the activity's.
func timedOut(err error) bool {
	var app *temporal.ApplicationError
	var te *temporal.TimeoutError
	return errors.As(err, &te) || (errors.As(err, &app) && app.Type() == ErrTimeout)
}
