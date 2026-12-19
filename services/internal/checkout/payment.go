package checkout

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
)

// payment is a provider reply that moved money or may still: Status captured | authorized | pending.
type payment struct{ ID, Status string }

// charge POSTs {url}/v1/payments under the key order-<id> with the client timeout timeout_ms. A 500, a
// 429 or a transport error (timeout and dropped connection included) is retried with the same key per
// payment_retry, after its backoff (P2b D15); nil payment_retry means one attempt. A 402, any other
// status and exhausted retries are errors. Delayed capture charges with capture_method manual.
func (s *Server) charge(ctx context.Context, a Attempt, order uint64) (p payment, err error) {
	method := ""
	if s.cfg.Payment.Capture == "delayed" {
		method = "manual"
	}
	body, _ := json.Marshal(struct { // flat ints and strings cannot fail
		Order         uint64 `json:"order"`
		Buyer         uint32 `json:"buyer"`
		Amount        uint64 `json:"amount"`
		CaptureMethod string `json:"capture_method,omitempty"`
	}{order, a.Buyer, uint64(a.Qty) * 100, method})
	err = s.withPaymentRetry(s.life, func() (bool, error) {
		var retry bool
		p, retry, err = s.chargeOnce(ctx, body, order)
		return retry, err
	})
	return p, err
}

// withPaymentRetry runs once until it succeeds, reports a failure that is not retried, or uses up
// payment_retry's attempts, waiting its backoff between tries; it gives up early when stop ends.
func (s *Server) withPaymentRetry(stop context.Context, once func() (retry bool, err error)) error {
	attempts, backoff := 1, Backoff{Kind: "none"}
	if r := s.cfg.Checkout.PaymentRetry; r != nil {
		attempts, backoff = max(1, int(r.MaxAttempts)), r.Backoff
	}
	for n := 1; ; n++ {
		retry, err := once()
		if err == nil || !retry || n >= attempts {
			return err
		}
		select {
		case <-time.After(s.delay(backoff, n)):
		case <-stop.Done():
			return stop.Err()
		}
	}
}

// retryable is D15's retry rule: a transport error (err set), a 500 or a 429.
func retryable(status int, err error) bool {
	return err != nil || status == http.StatusInternalServerError || status == http.StatusTooManyRequests
}

func paymentTimedOut(err error) bool {
	var timeout net.Error
	return errors.Is(err, context.DeadlineExceeded) || (errors.As(err, &timeout) && timeout.Timeout())
}

// providerPost makes one POST {url}+path under Idempotency-Key key and returns the status and up to
// 64 KiB of the body; err is a transport error.
func (s *Server) providerPost(ctx context.Context, path, key string, body []byte) (int, []byte, error) {
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, s.cfg.Payment.URL+path, bytes.NewReader(body))
	if err != nil {
		return 0, nil, err
	}
	req.Header.Set("Content-Type", "application/json")
	req.Header.Set("Idempotency-Key", key)
	resp, err := s.pay.Do(req)
	if err != nil {
		return 0, nil, err
	}
	defer drain(resp)
	raw, err := io.ReadAll(io.LimitReader(resp.Body, 64<<10))
	if err != nil {
		return 0, nil, err
	}
	return resp.StatusCode, raw, nil
}

// chargeOnce makes one payment call; retry reports whether D15 retries its failure.
func (s *Server) chargeOnce(ctx context.Context, body []byte, order uint64) (p payment, retry bool, err error) {
	status, raw, err := s.providerPost(ctx, "/v1/payments", fmt.Sprintf("order-%d", order), body)
	switch {
	case retryable(status, err):
		if err == nil {
			err = fmt.Errorf("payment: status %d", status)
		}
		return payment{}, true, err
	case status != http.StatusOK && status != http.StatusAccepted:
		return payment{}, false, fmt.Errorf("payment: status %d", status)
	}
	if err := json.Unmarshal(raw, &p); err != nil {
		return payment{}, false, fmt.Errorf("payment: bad %d body: %w", status, err)
	}
	if p.ID == "" || !slices.Contains([]string{"captured", "authorized", "pending"}, p.Status) {
		return payment{}, false, fmt.Errorf("payment: %d with id %q status %q", status, p.ID, p.Status)
	}
	return p, false, nil
}

// transition POSTs {url}/v1/payments/{id}/<op> under key, once. A 200, or a 400
// payment_unexpected_state (the payment is not in the state op starts from), is done; retry reports
// D15's retry rule for any other failure.
func (s *Server) transition(ctx context.Context, op, payID, key string) (retry bool, err error) {
	status, raw, err := s.providerPost(ctx, "/v1/payments/"+url.PathEscape(payID)+"/"+op, key, nil)
	switch {
	case retryable(status, err):
		if err == nil {
			err = fmt.Errorf("payment %s: status %d", op, status)
		}
		return true, err
	case status == http.StatusOK:
		return false, nil
	case status == http.StatusBadRequest:
		var e struct {
			Error struct {
				Code string `json:"code"`
			} `json:"error"`
		}
		if json.Unmarshal(raw, &e) == nil && e.Error.Code == "payment_unexpected_state" {
			return false, nil
		}
	}
	return false, fmt.Errorf("payment %s: status %d", op, status)
}

// refund refunds payID once under the key refund-order-<order>; a payment that is not captured
// (400 payment_unexpected_state, already refunded included) counts as done.
func (s *Server) refund(ctx context.Context, payID string, order uint64) error {
	_, err := s.transition(ctx, "refund", payID, fmt.Sprintf("refund-order-%d", order))
	return err
}

func (s *Server) orderStatus(ctx context.Context, order uint64) (string, error) {
	c, cancel := context.WithTimeout(ctx, s.dbTimeout)
	defer cancel()
	var status string
	err := s.pool.QueryRow(c, `SELECT status FROM orders WHERE id = $1`, order).Scan(&status)
	return status, err
}

// refundExpired records the id only after the idempotent provider operation has completed.
func (s *Server) refundExpired(ctx context.Context, payID string, order uint64) error {
	if err := s.refund(ctx, payID, order); err != nil {
		return err
	}
	return s.landIn(ctx, func(c context.Context) error {
		_, err := s.pool.Exec(c, `UPDATE orders SET refund_id = $2 WHERE id = $1 AND status = 'cancelled'`, order, payID)
		return err
	})
}

// paymentStatus GETs {url}/v1/payments/{id} and returns its status.
func (s *Server) paymentStatus(ctx context.Context, payID string) (string, error) {
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, s.cfg.Payment.URL+"/v1/payments/"+url.PathEscape(payID), nil)
	if err != nil {
		return "", err
	}
	resp, err := s.pay.Do(req)
	if err != nil {
		return "", err
	}
	defer drain(resp)
	if resp.StatusCode != http.StatusOK {
		return "", fmt.Errorf("payment status: %d", resp.StatusCode)
	}
	var p payment
	if err := json.NewDecoder(io.LimitReader(resp.Body, 64<<10)).Decode(&p); err != nil {
		return "", fmt.Errorf("payment status: %w", err)
	}
	if p.Status == "" {
		return "", errors.New("payment status: empty")
	}
	return p.Status, nil
}

// drain reads what is left of the body (bounded) and closes it, so the connection is reused.
func drain(resp *http.Response) {
	_, _ = io.Copy(io.Discard, io.LimitReader(resp.Body, 64<<10))
	_ = resp.Body.Close()
}
