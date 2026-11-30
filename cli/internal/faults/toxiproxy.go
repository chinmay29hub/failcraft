package faults

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"strings"
	"sync/atomic"
	"time"
)

// Toxiproxy is a client for the Toxiproxy HTTP API (Base like "http://127.0.0.1:8474").
type Toxiproxy struct {
	Base string
	HTTP *http.Client // nil: a client with a 10 s timeout
	seq  atomic.Uint64
}

var defaultHTTP = &http.Client{Timeout: 10 * time.Second}

func (t *Toxiproxy) do(ctx context.Context, method, path string, body any) error {
	var rd io.Reader
	if body != nil {
		b, err := json.Marshal(body)
		if err != nil {
			return err
		}
		rd = bytes.NewReader(b)
	}
	req, err := http.NewRequestWithContext(ctx, method, strings.TrimRight(t.Base, "/")+path, rd)
	if err != nil {
		return err
	}
	if body != nil {
		req.Header.Set("Content-Type", "application/json")
	}
	c := t.HTTP
	if c == nil {
		c = defaultHTTP
	}
	resp, err := c.Do(req)
	if err != nil {
		return fmt.Errorf("toxiproxy %s %s: %w", method, path, err)
	}
	defer func() { _ = resp.Body.Close() }()
	msg, _ := io.ReadAll(io.LimitReader(resp.Body, 4<<10))
	if resp.StatusCode < 200 || resp.StatusCode > 299 {
		return fmt.Errorf("toxiproxy %s %s: status %d: %s", method, path, resp.StatusCode, strings.TrimSpace(string(msg)))
	}
	return nil
}

func proxyPath(proxy string) string { return "/proxies/" + url.PathEscape(proxy) }

// AddLatency delays every response of the proxy by latencyMS ± jitterMS and returns the toxic's name.
func (t *Toxiproxy) AddLatency(ctx context.Context, proxy string, latencyMS, jitterMS uint32) (toxic string, err error) {
	toxic = fmt.Sprintf("failcraft-latency-%d", t.seq.Add(1))
	err = t.do(ctx, http.MethodPost, proxyPath(proxy)+"/toxics", map[string]any{
		"name": toxic, "type": "latency", "stream": "downstream", "toxicity": 1,
		"attributes": map[string]any{"latency": latencyMS, "jitter": jitterMS},
	})
	return toxic, err
}

func (t *Toxiproxy) RemoveToxic(ctx context.Context, proxy, toxic string) error {
	return t.do(ctx, http.MethodDelete, proxyPath(proxy)+"/toxics/"+url.PathEscape(toxic), nil)
}

// SetEnabled false drops the proxy's connections and refuses new ones.
func (t *Toxiproxy) SetEnabled(ctx context.Context, proxy string, enabled bool) error {
	return t.do(ctx, http.MethodPost, proxyPath(proxy), map[string]bool{"enabled": enabled})
}

// Reset enables every proxy and removes every toxic.
func (t *Toxiproxy) Reset(ctx context.Context) error {
	return t.do(ctx, http.MethodPost, "/reset", nil)
}
