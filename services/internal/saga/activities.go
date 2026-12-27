package saga

import (
	"context"
	"sync/atomic"

	"go.temporal.io/sdk/activity"
)

// Impl runs the activities. Pay calls the payment provider; Confirm and Cancel call the checkout that owns the order.
// OnRetry runs when a Pay attempt is not the first; OnCompensate after a Cancel lands. Either may be nil.
type Impl struct {
	PayFn                 func(context.Context, Input) (PayResult, error)
	ConfirmFn             func(context.Context, Input, PayResult) (bool, error)
	CancelFn              func(context.Context, Input) error
	OnRetry, OnCompensate func()
	OnBusy                func(running int64) // Pay attempts running now, after each start and end; nil: not reported

	active atomic.Int64 // activities running now
}

// pending is the number of activities running (unexported: every exported method is registered as an activity): the CLI waits for it to reach 0 before it judges a run.
func (a *Impl) pending() int64 { return a.active.Load() }

func (a *Impl) busy(n int64) {
	if a.OnBusy != nil {
		a.OnBusy(n)
	}
}

func (a *Impl) Pay(ctx context.Context, in Input) (PayResult, error) {
	a.busy(a.active.Add(1))
	defer func() { a.busy(a.active.Add(-1)) }()
	if a.OnRetry != nil && activity.GetInfo(ctx).Attempt > 1 {
		a.OnRetry()
	}
	return a.PayFn(ctx, in)
}

func (a *Impl) Confirm(ctx context.Context, in Input, p PayResult) (bool, error) {
	a.busy(a.active.Add(1))
	defer func() { a.busy(a.active.Add(-1)) }()
	return a.ConfirmFn(ctx, in, p)
}

func (a *Impl) Cancel(ctx context.Context, in Input) error {
	a.busy(a.active.Add(1))
	defer func() { a.busy(a.active.Add(-1)) }()
	if err := a.CancelFn(ctx, in); err != nil {
		return err
	}
	if a.OnCompensate != nil {
		a.OnCompensate()
	}
	return nil
}
