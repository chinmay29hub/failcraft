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
	s.inflight.Add(1)
	defer s.inflight.Add(-1)
	s.takeThread()
	defer func() { <-s.threads }()
	if err := s.onEvent(ctx, ev); err != nil {
		svc.WriteJSON(w, http.StatusInternalServerError, reply{Outcome: "error", Code: "internal"})
		return
	}
	svc.WriteJSON(w, http.StatusOK, reply{Outcome: "ok"})
}

// onEvent applies terminal payment changes to the order. A captured event that cannot
// confirm because cancellation already won must refund, even when they raced.
func (s *Server) onEvent(ctx context.Context, ev webhookEvent) error {
	order, payID := ev.Payment.Order, ev.Payment.ID
	c, cancel := context.WithTimeout(ctx, s.dbTimeout)
	defer cancel()
	switch ev.Type {
	case "payment.declined":
		return s.store.Cancel(c, order, "payment_failed")
	case "payment.captured":
		confirmed, err := s.store.Confirm(c, order, payID)
		if err != nil || confirmed {
			return err
		}
		var status string
		if err := s.pool.QueryRow(c, `SELECT status FROM orders WHERE id = $1`, order).Scan(&status); err != nil {
			if errors.Is(err, pgx.ErrNoRows) {
				return nil
			}
			return err
		}
		if status == "cancelled" {
			if s.cfg.expiryEnabled() {
				return s.refundExpired(s.life, payID, order)
			}
			return s.refund(ctx, payID, order)
		}
	}
	return nil
}
