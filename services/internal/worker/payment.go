package worker

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"math/rand/v2"
	"net/http"
	"net/url"
	"time"

	"github.com/chinmay29hub/failcraft/services/internal/mq"
)

type paymentClient struct {
	base *url.URL
	http http.Client
}

type payment struct {
	ID     string `json:"id"`
	Status string `json:"status"`
}

func newPaymentClient(addr string, ms uint32) (*paymentClient, error) {
	u, err := url.Parse(addr)
	if err != nil || u.Host == "" || (u.Scheme != "http" && u.Scheme != "https") ||
		u.User != nil || u.RawQuery != "" || u.Fragment != "" {
		return nil, errors.New("FAILCRAFT_PAY_URL must be an HTTP base URL")
	}
	timeout := time.Duration(ms) * time.Millisecond
	if timeout == 0 {
		timeout = 2 * time.Second
	}
	return &paymentClient{base: u, http: http.Client{
		Timeout: timeout,
		CheckRedirect: func(*http.Request, []*http.Request) error {
			return http.ErrUseLastResponse
		},
	}}, nil
}

func (p *paymentClient) post(ctx context.Context, endpoint *url.URL, key string, body []byte) (int, []byte, error) {
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, endpoint.String(), bytes.NewReader(body))
	if err != nil {
		return 0, nil, err
	}
	req.Header.Set("Content-Type", "application/json")
	req.Header.Set("Idempotency-Key", key)
	resp, err := p.http.Do(req)
	if err != nil {
		return 0, nil, err
	}
	defer func() { _ = resp.Body.Close() }()
	raw, err := io.ReadAll(io.LimitReader(resp.Body, 64<<10))
	return resp.StatusCode, raw, err
}

func (w *Worker) charge(ctx context.Context, order uint64, m mq.Message, rng *rand.Rand) (payment, bool, error) {
	req := struct {
		Order         uint64 `json:"order"`
		Buyer         uint32 `json:"buyer"`
		Amount        uint32 `json:"amount"`
		CaptureMethod string `json:"capture_method,omitempty"`
	}{Order: order, Buyer: m.Buyer, Amount: m.Qty}
	if w.cfg.Payment.Capture == "delayed" {
		req.CaptureMethod = "manual"
	}
	body, _ := json.Marshal(req)
	key := fmt.Sprintf("order-%d", order)
	endpoint := w.pay.base.JoinPath("v1/payments")
	unknown := false
	var previous time.Duration
	for attempt := uint32(1); ; attempt++ {
		code, raw, err := w.pay.post(ctx, endpoint, key, body)
		if code == http.StatusPaymentRequired && err == nil {
			return payment{Status: "declined"}, false, nil
		}
		if (code == http.StatusOK || code == http.StatusAccepted) && err == nil {
			var pay payment
			if err := json.Unmarshal(raw, &pay); err != nil {
				return payment{}, true, err
			}
			switch pay.Status {
			case "captured", "authorized", "pending":
				if pay.ID != "" {
					return pay, false, nil
				}
			}
			return payment{}, true, errors.New("provider returned an invalid payment")
		}
		retry := err != nil || code == http.StatusInternalServerError || code == http.StatusTooManyRequests
		unknown = unknown || err != nil
		if err == nil {
			err = fmt.Errorf("worker payment returned HTTP %d", code)
		}
		previous = retryDelay(w.policy.PaymentRetry, attempt, previous, rng)
		if !retry || attempt >= w.policy.PaymentRetry.MaxAttempts || !wait(ctx, previous) {
			return payment{}, unknown, err
		}
	}
}

func (p *paymentClient) transition(ctx context.Context, op, id string, order uint64) error {
	endpoint := p.base.JoinPath("v1/payments", url.PathEscape(id), op)
	key := fmt.Sprintf("%s-order-%d", op, order)
	code, raw, err := p.post(ctx, endpoint, key, nil)
	if err != nil {
		return err
	}
	if code == http.StatusOK {
		return nil
	}
	if code == http.StatusBadRequest {
		var failure struct {
			Error struct{ Code string } `json:"error"`
		}
		if json.Unmarshal(raw, &failure) == nil && failure.Error.Code == "payment_unexpected_state" {
			return nil
		}
	}
	return fmt.Errorf("payment %s returned HTTP %d", op, code)
}
