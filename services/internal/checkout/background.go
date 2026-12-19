package checkout

import (
	"context"
	"fmt"
	"net/http"
	"sync"
	"sync/atomic"
	"time"

	"github.com/chinmay29hub/failcraft/services/internal/svc"
)

// runWork is one run's background work: it ends at shutdown or when /admin/reset starts the next run.
type runWork struct {
	ctx    context.Context
	cancel context.CancelFunc
	n      atomic.Int64 // goroutines still running
}

// background holds the current run's work; reset swaps it, so the old goroutines count only themselves.
type background struct {
	mu  sync.Mutex
	cur *runWork
}

func newRunWork(life context.Context) *runWork {
	ctx, cancel := context.WithCancel(life)
	return &runWork{ctx: ctx, cancel: cancel}
}

// spawn runs fn in a goroutine under the current run's context, counted in outstanding until it returns.
func (b *background) spawn(fn func(ctx context.Context)) {
	b.mu.Lock()
	w := b.cur
	w.n.Add(1)
	b.mu.Unlock()
	go func() {
		defer w.n.Add(-1)
		fn(w.ctx)
	}()
}

// restart cancels the current run's work and starts a fresh, empty one.
func (b *background) restart(life context.Context) {
	b.mu.Lock()
	b.cur.cancel()
	b.cur = newRunWork(life)
	b.mu.Unlock()
}

func (b *background) outstanding() int64 {
	b.mu.Lock()
	defer b.mu.Unlock()
	return b.cur.n.Load()
}

func (s *Server) backgroundHandler(w http.ResponseWriter, _ *http.Request) {
	svc.WriteJSON(w, http.StatusOK, map[string]int64{"outstanding": s.bg.outstanding()})
}

// checkStatus polls a pending payment in the background (P2b D15): at first_after_ms, then every
// interval_ms, at most max_checks times. captured confirms the order, declined cancels it (stock
// restored); a failed check counts as one; still pending after the last check leaves it pending.
func (s *Server) checkStatus(order uint64, payID string) {
	sc := *s.cfg.Payment.StatusCheck
	s.bg.spawn(func(ctx context.Context) {
		wait := time.Duration(sc.FirstAfterMS) * time.Millisecond
		for range sc.MaxChecks {
			if !sleep(ctx, wait) {
				return
			}
			wait = time.Duration(sc.IntervalMS) * time.Millisecond
			switch st, _ := s.paymentStatus(ctx, payID); st {
			case "captured":
				var confirmed bool
				err := s.landIn(ctx, func(c context.Context) (err error) {
					confirmed, err = s.store.Confirm(c, order, payID)
					return err
				})
				if err == nil && !confirmed && s.cfg.expiryEnabled() {
					if status, err := s.orderStatus(ctx, order); err == nil && status == "cancelled" {
						_ = s.refundExpired(ctx, payID, order)
					}
				}
				return
			case "declined":
				_ = s.landIn(ctx, func(c context.Context) error { return s.store.Cancel(c, order, "payment_failed") })
				return
			}
		}
	})
}

// captureLater captures an authorized payment in the background (delayed capture): after
// capture_after_ms it POSTs the capture under the key capture-order-<order>, retried per
// payment_retry. A capture that finds the payment auto-voided (payment_unexpected_state) is left
// alone: the order stays confirmed with no money behind it, the lesson the checks show.
func (s *Server) captureLater(order uint64, payID string) {
	after := time.Duration(s.cfg.Payment.CaptureAfterMS) * time.Millisecond
	key := fmt.Sprintf("capture-order-%d", order)
	s.bg.spawn(func(ctx context.Context) {
		if !sleep(ctx, after) {
			return
		}
		_ = s.withPaymentRetry(ctx, func() (bool, error) { return s.transition(ctx, "capture", payID, key) })
	})
}

// sleep waits d, or reports false when ctx ends first.
func sleep(ctx context.Context, d time.Duration) bool {
	t := time.NewTimer(d)
	defer t.Stop()
	select {
	case <-t.C:
		return true
	case <-ctx.Done():
		return false
	}
}
