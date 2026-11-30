package checkout

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"net/http"

	"github.com/jackc/pgx/v5"

	"github.com/chinmay29hub/failcraft/services/internal/svc"
)

// webhookEvent is fakepay's event body; the payment's other fields (buyer, amount) are ignored.
type webhookEvent struct {
	ID      string `json:"id"`
	Type    string `json:"type"`
	Payment struct {
		ID     string `json:"id"`
		Order  uint64 `json:"order"`
		Status string `json:"status"`
	} `json:"payment"`
}

// webhook handles POST /webhooks/payments on a checkout thread, without idempotency: each event acts
// on the order's current status, one attempt under db_timeout_ms. 200 when done, 400 for a bad body,
// 500 on a DB or provider error (fakepay never redelivers: P2b D8).
func (s *Server) webhook(w http.ResponseWriter, r *http.Request) {
	var ev webhookEvent
	dec := json.NewDecoder(http.MaxBytesReader(w, r.Body, 64<<10))
	err := dec.Decode(&ev)
	if _, extra := dec.Token(); err != nil || !errors.Is(extra, io.EOF) || ev.Type == "" || ev.Payment.ID == "" || ev.Payment.Order == 0 {
		svc.WriteJSON(w, http.StatusBadRequest, reply{Outcome: "error", Code: "bad_request"})
		return
	}
	ctx := context.WithoutCancel(r.Context()) // like checkout: a sender that gives up does not stop the work
	s.takeThread()
	defer func() { <-s.threads }()
	if err := s.onEvent(ctx, ev); err != nil {
		svc.WriteJSON(w, http.StatusInternalServerError, reply{Outcome: "error", Code: "internal"})
		return
	}
	svc.WriteJSON(w, http.StatusOK, reply{Outcome: "ok"})
}

// onEvent: payment.captured confirms a pending order and refunds a cancelled one; payment.declined
// cancels a pending order (stock restored); anything else, an unknown order included, does nothing.
// Confirm and Cancel are guarded by status, so a race with checkStatus or execute is harmless.
func (s *Server) onEvent(ctx context.Context, ev webhookEvent) error {
	if ev.Type != "payment.captured" && ev.Type != "payment.declined" {
		return nil
	}
	order, payID := ev.Payment.Order, ev.Payment.ID
	c, cancel := context.WithTimeout(ctx, s.dbTimeout)
	defer cancel()
	var status string
	err := s.pool.QueryRow(c, `SELECT status FROM orders WHERE id = $1`, order).Scan(&status)
	switch {
	case errors.Is(err, pgx.ErrNoRows):
		return nil
	case err != nil:
		return err
	}
	switch {
	case ev.Type == "payment.captured" && status == "pending":
		return s.store.Confirm(c, order, payID)
	case ev.Type == "payment.captured" && status == "cancelled":
		return s.refund(ctx, payID, order)
	case ev.Type == "payment.declined" && status == "pending":
		return s.store.Cancel(c, order)
	}
	return nil
}
