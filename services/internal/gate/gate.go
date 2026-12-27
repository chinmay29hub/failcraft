package gate

import (
	"bytes"
	"context"
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/http/httputil"
	"net/url"
	"sync"
	"time"

	"github.com/chinmay29hub/failcraft/services/internal/svc"
)

type Config struct {
	BoxID    string          `json:"box_id"`
	Kind     string          `json:"kind"`
	Policy   json.RawMessage `json:"policy"`
	Upstream string          `json:"upstream"`
}

type Decision struct {
	Pass   bool
	Status int
	Body   any
	Ticket *Ticket
	Delay  time.Duration
	proof  string
}

type Visit struct {
	Buyer  uint32
	Ticket *Ticket
	NowNS  int64
	Bot    bool
}

type RunConfig struct {
	Seed         uint64  `json:"seed"`
	Stock        int64   `json:"stock"`
	OpenMS       uint32  `json:"open_ms"`
	BotSolveProb float64 `json:"bot_solve_prob"`
	Epoch        string  `json:"epoch,omitempty"`
}

// Policy is called serially by Gate.
type Policy interface {
	Advance(nowNs int64)
	Decide(Visit) Decision
	Done(buyer uint32, ticket *Ticket, outcome string)
	Reset(RunConfig)
}

type Gate struct {
	box     string
	key     []byte
	policy  Policy
	metrics *svc.Metrics
	proxy   *httputil.ReverseProxy

	mu      sync.Mutex
	run     string
	started time.Time
}

// Build constructs a lottery or bot-filter service from its real-mode configuration.
func Build(kind string) svc.Build {
	return func(_ context.Context, raw []byte, env func(string) string) (http.Handler, func(), error) {
		var cfg Config
		if err := json.Unmarshal(raw, &cfg); err != nil {
			return nil, nil, fmt.Errorf("decode configuration: %w", err)
		}
		if cfg.Kind != kind {
			return nil, nil, fmt.Errorf("configuration kind must be %s", kind)
		}
		key, err := hex.DecodeString(env("FAILCRAFT_GATE_KEY"))
		if err != nil || len(key) != 32 {
			return nil, nil, errors.New("FAILCRAFT_GATE_KEY must be 32 hex-encoded bytes")
		}

		metrics := svc.NewMetrics()
		var policy Policy
		switch kind {
		case "lottery":
			var config LotteryConfig
			if err := json.Unmarshal(cfg.Policy, &config); err != nil {
				return nil, nil, fmt.Errorf("decode lottery policy: %w", err)
			}
			policy, err = NewLottery(config, cfg.BoxID, metrics)
		case "bot_filter":
			var config BotFilterConfig
			if err := json.Unmarshal(cfg.Policy, &config); err != nil {
				return nil, nil, fmt.Errorf("decode bot filter policy: %w", err)
			}
			policy, err = NewBotFilter(config, cfg.BoxID, metrics)
		default:
			return nil, nil, fmt.Errorf("unknown gate kind %q", kind)
		}
		if err != nil {
			return nil, nil, err
		}
		gate, err := New(cfg, key, policy, metrics)
		if err != nil {
			return nil, nil, err
		}
		return gate.Handler(), nil, nil
	}
}

func New(cfg Config, key []byte, policy Policy, metrics *svc.Metrics) (*Gate, error) {
	dest, err := url.Parse(cfg.Upstream)
	if cfg.BoxID == "" || len(key) != 32 || policy == nil {
		return nil, errors.New("gate requires a box ID, 32-byte key and policy")
	}
	if err != nil || dest.Host == "" || (dest.Scheme != "http" && dest.Scheme != "https") ||
		dest.User != nil || dest.RawQuery != "" || dest.Fragment != "" {
		return nil, errors.New("gate upstream must be an HTTP base URL")
	}
	g := &Gate{box: cfg.BoxID, key: bytes.Clone(key), policy: policy, metrics: metrics, run: rand.Text()}
	g.proxy = &httputil.ReverseProxy{
		Rewrite: func(r *httputil.ProxyRequest) {
			r.SetURL(dest)
			// The filter never issues an admission cookie. Its downstream gate receives the poll.
			if cfg.Kind == "bot_filter" {
				return
			}
			r.Out.Header.Del("Cookie")
			for _, cookie := range r.In.Cookies() {
				if cookie.Name != cookieName {
					r.Out.AddCookie(cookie)
				}
			}
		},
		ModifyResponse: observeOutcome,
	}
	return g, nil
}

func (g *Gate) Handler() http.Handler {
	mux := http.NewServeMux()
	svc.MountAdmin(mux, g.metrics, nil)
	mux.HandleFunc("POST /admin/reset", g.reset)
	mux.HandleFunc("POST /admin/start", g.start)
	mux.HandleFunc("POST /checkout", g.checkout)
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Method == http.MethodPost && r.URL.Path == "/admin/metrics/drain" {
			g.mu.Lock()
			if !g.started.IsZero() {
				g.policy.Advance(time.Since(g.started).Nanoseconds())
			}
			g.mu.Unlock()
		}
		mux.ServeHTTP(w, r)
	})
}

func (g *Gate) reset(w http.ResponseWriter, r *http.Request) {
	var body RunConfig
	if err := svc.DecodeJSON(w, r, &body); err != nil || body.Stock < 0 || !validProbability(body.BotSolveProb) || len(body.Epoch) > 64 {
		svc.WriteJSON(w, http.StatusBadRequest, map[string]string{"error": "invalid gate reset"})
		return
	}
	g.mu.Lock()
	g.started = time.Time{}
	g.run = body.Epoch
	if g.run == "" {
		g.run = rand.Text()
	}
	g.metrics.Reset()
	g.policy.Reset(body)
	g.mu.Unlock()
	w.WriteHeader(http.StatusNoContent)
}

func (g *Gate) start(w http.ResponseWriter, r *http.Request) {
	var cfg struct {
		StartUnixNs int64 `json:"start_unix_ns"`
	}
	if r.ContentLength != 0 && (svc.DecodeJSON(w, r, &cfg) != nil || cfg.StartUnixNs < 0) {
		svc.WriteJSON(w, http.StatusBadRequest, map[string]string{"error": "invalid gate start"})
		return
	}
	g.mu.Lock()
	if g.started.IsZero() {
		g.started = time.Now()
		if cfg.StartUnixNs != 0 {
			g.started = g.started.Add(time.Unix(0, cfg.StartUnixNs).Sub(g.started))
		}
	}
	g.mu.Unlock()
	w.WriteHeader(http.StatusNoContent)
}

func (g *Gate) checkout(w http.ResponseWriter, r *http.Request) {
	body, err := io.ReadAll(http.MaxBytesReader(w, r.Body, 4<<10))
	var req struct {
		Buyer *uint32 `json:"buyer"`
	}
	if err != nil || json.Unmarshal(body, &req) != nil || req.Buyer == nil {
		svc.WriteJSON(w, http.StatusBadRequest, map[string]string{"error": "invalid checkout request"})
		return
	}
	buyer := *req.Buyer
	actor := r.Header.Get("Failcraft-Actor")
	if actor != "" && actor != "human" && actor != "bot" {
		svc.WriteJSON(w, http.StatusBadRequest, map[string]string{"error": "invalid Failcraft-Actor"})
		return
	}
	decision, run := g.decide(r, buyer, actor == "bot")
	if decision.Delay > 0 {
		timer := time.NewTimer(decision.Delay)
		defer timer.Stop()
		select {
		case <-r.Context().Done():
			return
		case <-timer.C:
		}
		g.mu.Lock()
		sameRun := g.run == run
		g.mu.Unlock()
		if !sameRun {
			svc.WriteJSON(w, http.StatusServiceUnavailable, map[string]string{"error": "gate run changed"})
			return
		}
	}
	if decision.Ticket != nil {
		http.SetCookie(w, &http.Cookie{Name: cookieName, Value: Sign(g.key, *decision.Ticket), //nolint:gosec // local HTTP runs need the signed cookie, HTTPS also sets Secure
			Path: "/", HttpOnly: true, SameSite: http.SameSiteStrictMode, Secure: r.TLS != nil})
	}
	if !decision.Pass {
		svc.WriteJSON(w, decision.Status, decision.Body)
		return
	}

	var outcome string
	ctx := context.WithValue(context.WithoutCancel(r.Context()), outcomeKey{}, &outcome)
	upstream := r.Clone(ctx)
	upstream.Body = io.NopCloser(bytes.NewReader(body))
	if decision.proof != "" {
		upstream.Header.Add(AdmissionHeader, decision.proof)
	}
	g.proxy.ServeHTTP(w, upstream)
	g.mu.Lock()
	if run == g.run {
		g.policy.Done(buyer, decision.Ticket, outcome)
	}
	g.mu.Unlock()
}

func (g *Gate) decide(r *http.Request, buyer uint32, bot bool) (Decision, string) {
	g.mu.Lock()
	defer g.mu.Unlock()
	if g.started.IsZero() || time.Now().Before(g.started) {
		return Decision{Status: http.StatusServiceUnavailable, Body: map[string]string{"error": "gate has not started"}}, g.run
	}
	now := time.Since(g.started).Nanoseconds()
	var ticket *Ticket
	if cookie, err := r.Cookie(cookieName); err == nil {
		if decoded, err := Verify(g.key, cookie.Value, g.box, buyer, now); err == nil && decoded.Run == g.run {
			ticket = &decoded
		}
	}
	g.policy.Advance(now)
	decision := g.policy.Decide(Visit{Buyer: buyer, Ticket: ticket, NowNS: now, Bot: bot})
	if decision.Ticket != nil {
		decision.Ticket.Box, decision.Ticket.Buyer, decision.Ticket.Run = g.box, buyer, g.run
		if decision.Pass && decision.Ticket.Admitted {
			proof := *decision.Ticket
			proof.ExpNs = g.started.Add(time.Duration(proof.ExpNs)).UnixNano()
			decision.proof = Sign(g.key, proof)
		}
	}
	return decision, g.run
}

type outcomeKey struct{}

func observeOutcome(resp *http.Response) error {
	// Keep the complete upstream response available even when its body exceeds the inspection limit.
	const maxOutcome = 4 << 10
	body, err := io.ReadAll(io.LimitReader(resp.Body, maxOutcome+1))
	if err != nil {
		return err
	}
	resp.Body = struct {
		io.Reader
		io.Closer
	}{io.MultiReader(bytes.NewReader(body), resp.Body), resp.Body}
	var result struct {
		Outcome string `json:"outcome"`
	}
	if outcome, ok := resp.Request.Context().Value(outcomeKey{}).(*string); ok &&
		len(body) <= maxOutcome && json.Unmarshal(body, &result) == nil {
		*outcome = result.Outcome
	}
	return nil
}
