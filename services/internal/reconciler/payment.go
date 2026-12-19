package reconciler

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"strconv"
	"time"
)

type provider struct {
	url    *url.URL
	client http.Client
}

type payment struct {
	ID     string `json:"id"`
	Status string `json:"status"`
}

func newProvider(addr string, ms uint32) (*provider, error) {
	u, err := url.Parse(addr)
	if err != nil || u.Host == "" || (u.Scheme != "http" && u.Scheme != "https") ||
		u.User != nil || u.RawQuery != "" || u.Fragment != "" {
		return nil, errors.New("FAILCRAFT_PAY_URL must be an HTTP base URL")
	}
	timeout := time.Duration(ms) * time.Millisecond
	if timeout == 0 {
		timeout = 2 * time.Second
	}
	return &provider{url: u, client: http.Client{
		Timeout: timeout,
		CheckRedirect: func(*http.Request, []*http.Request) error {
			return http.ErrUseLastResponse
		},
	}}, nil
}

func (p *provider) latest(ctx context.Context, order uint64) (payment, error) {
	u := p.url.JoinPath("v1/payments")
	q := u.Query()
	q.Set("order", strconv.FormatUint(order, 10))
	q.Set("include_in_flight", "true")
	u.RawQuery = q.Encode()
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, u.String(), nil)
	if err != nil {
		return payment{}, err
	}
	resp, err := p.client.Do(req)
	if err != nil {
		return payment{}, err
	}
	defer func() { _ = resp.Body.Close() }()
	if resp.StatusCode == http.StatusNotFound {
		return payment{}, nil
	}
	if resp.StatusCode != http.StatusOK {
		return payment{}, fmt.Errorf("payment lookup returned HTTP %d", resp.StatusCode)
	}
	var result struct {
		Data []payment `json:"data"`
	}
	if err := json.NewDecoder(io.LimitReader(resp.Body, 1<<20)).Decode(&result); err != nil {
		return payment{}, err
	}
	if len(result.Data) == 0 {
		return payment{}, nil
	}
	latest := result.Data[len(result.Data)-1]
	if latest.ID == "" || latest.Status == "" {
		return payment{}, errors.New("invalid payment record")
	}
	return latest, nil
}

func (p *provider) refund(ctx context.Context, id string) error {
	u := p.url.JoinPath("v1/payments", url.PathEscape(id), "refund")
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, u.String(), http.NoBody)
	if err != nil {
		return err
	}
	req.Header.Set("Idempotency-Key", "refund-"+id)
	resp, err := p.client.Do(req)
	if err != nil {
		return err
	}
	defer func() { _ = resp.Body.Close() }()
	if resp.StatusCode != http.StatusOK {
		return fmt.Errorf("payment refund returned HTTP %d", resp.StatusCode)
	}
	var result payment
	if err := json.NewDecoder(io.LimitReader(resp.Body, 64<<10)).Decode(&result); err != nil {
		return err
	}
	if result.ID != id || result.Status != "refunded" {
		return errors.New("provider did not confirm the refund")
	}
	return nil
}
