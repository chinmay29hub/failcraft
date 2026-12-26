package checkout

import (
	"context"
	"fmt"
	"net/http"

	"github.com/chinmay29hub/failcraft/services/internal/saga"
	"github.com/chinmay29hub/failcraft/services/internal/svc"
)

// executeSaga pays through the order saga: it starts workflow OrderSaga and holds its thread until the
// workflow ends, as a synchronous payment call would. The saga retries Pay and runs Confirm or Cancel by
// calling back into sagaConfirm and sagaCancel; everything after (pending, expiry, captures) is the direct rules.
func (s *Server) executeSaga(ctx context.Context, a Attempt, order uint64) reply {
	p := s.cfg.Payment
	timeout := uint64(p.TimeoutMS)
	if w := s.paymentWindowMS.Load(); w > 0 {
		timeout = min(timeout, w)
	}
	in := saga.Input{
		// The key is scoped by run and order: keys repeat across runs, and without idempotency across orders.
		Key:   fmt.Sprintf("%s.%s.%d", a.Key, s.sagaRun.Load(), order),
		Order: order, Buyer: a.Buyer, SKU: a.SKU, Qty: a.Qty, Amount: int64(a.Qty) * 100,
		Callback: s.cfg.Saga.Callback, PayTimeout: int64(timeout), Expiry: s.cfg.expiryEnabled(), //nolint:gosec // timeout_ms is a uint32
	}
	var out saga.Result
	run, err := saga.Start(ctx, s.saga, in)
	if err == nil {
		err = run.Get(ctx, &out)
	}
	if err != nil {
		return reply{Outcome: "error", OrderID: order, Code: "saga"}
	}
	switch out.Status {
	case saga.Confirmed:
		return s.afterConfirm(order, payment{ID: out.PaymentID, Status: out.PayStatus}, out.Confirmed)
	case saga.Pending:
		if out.PaymentID != "" && p.StatusCheck != nil {
			s.checkStatus(order, out.PaymentID)
		}
		return reply{Outcome: "pending", OrderID: order}
	}
	return reply{Outcome: "payment_failed", OrderID: order}
}

func (s *Server) sagaConfirm(w http.ResponseWriter, r *http.Request) {
	var req struct {
		Order     uint64 `json:"order"`
		PaymentID string `json:"payment_id"`
	}
	if err := svc.DecodeJSON(w, r, &req); err != nil || req.Order == 0 || req.PaymentID == "" {
		svc.WriteJSON(w, http.StatusBadRequest, reply{Outcome: "error", Code: "bad_request"})
		return
	}
	var confirmed bool
	if s.land(func(c context.Context) (err error) {
		confirmed, err = s.store.Confirm(c, req.Order, req.PaymentID)
		return err
	}) != nil {
		svc.WriteJSON(w, http.StatusServiceUnavailable, reply{Outcome: "error", Code: "shutdown"})
		return
	}
	svc.WriteJSON(w, http.StatusOK, map[string]bool{"confirmed": confirmed})
}

func (s *Server) sagaCancel(w http.ResponseWriter, r *http.Request) {
	var req struct {
		Order uint64 `json:"order"`
	}
	if err := svc.DecodeJSON(w, r, &req); err != nil || req.Order == 0 {
		svc.WriteJSON(w, http.StatusBadRequest, reply{Outcome: "error", Code: "bad_request"})
		return
	}
	if s.land(func(c context.Context) error { return s.store.Cancel(c, req.Order, "payment_failed") }) != nil {
		svc.WriteJSON(w, http.StatusServiceUnavailable, reply{Outcome: "error", Code: "shutdown"})
		return
	}
	svc.WriteJSON(w, http.StatusOK, map[string]string{"status": "cancelled"})
}
