// Package fakepay is a deterministic payment-provider stub with Stripe-like idempotency.
package fakepay

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"hash/fnv"
	"math/rand/v2"
	"net/http"
	"regexp"
	"strconv"
	"sync"
	"time"

	"github.com/chinmay29hub/failcraft/services/internal/dist"
	"github.com/chinmay29hub/failcraft/services/internal/svc"
)

type Config struct {
	BoxID       string    `json:"box_id"`
	Latency     dist.Dist `json:"latency"`
	FailProb    float64   `json:"fail_prob"`            // -> 402 card_declined
	ErrorProb   float64   `json:"error_prob"`           // -> 500 api_error
	UnknownProb float64   `json:"unknown_outcome_prob"` // capture, then drop the connection without a response
}

// ParseConfig decodes a Config strictly and validates it.
func ParseConfig(b []byte) (Config, error) {
	var c Config
	dec := json.NewDecoder(bytes.NewReader(b))
	dec.DisallowUnknownFields()
	if err := dec.Decode(&c); err != nil {
		return Config{}, fmt.Errorf("fakepay config: %w", err)
	}
	if c.Latency.Kind == "" {
		return Config{}, fmt.Errorf("fakepay config: latency is required")
	}
	return c, c.validateProbs()
}

func (c Config) validateProbs() error {
	for name, p := range map[string]float64{"fail_prob": c.FailProb, "error_prob": c.ErrorProb, "unknown_outcome_prob": c.UnknownProb} {
		if !(p >= 0 && p <= 1) {
			return fmt.Errorf("fakepay config: %s %v is not in [0,1]", name, p)
		}
	}
	return nil
}

var keyRE = regexp.MustCompile(`^[A-Za-z0-9._:-]{1,128}$`)

var seedRE = regexp.MustCompile(`^[0-9a-f]{16}$`)

type Server struct {
	box     string // cfg.BoxID, immutable
	mu      sync.Mutex
	cfg     Config
	seed    uint64
	st      *store
	metrics *svc.Metrics
}

func New(cfg Config) *Server {
	return &Server{box: cfg.BoxID, cfg: cfg, st: newStore(), metrics: svc.NewMetrics()}
}

func (s *Server) Handler() http.Handler {
	mux := http.NewServeMux()
	mux.HandleFunc("POST /v1/payments", s.pay)
	mux.HandleFunc("GET /admin/snapshot", s.snapshot)
	mux.HandleFunc("POST /admin/reset", s.reset)
	mux.HandleFunc("POST /admin/config", s.config)
	svc.MountAdmin(mux, s.metrics, func(context.Context) error { return nil })
	return mux
}

func errorBody(typ, code string) []byte {
	b, _ := json.Marshal(map[string]any{"error": struct {
		Type string `json:"type"`
		Code string `json:"code,omitempty"`
	}{typ, code}})
	return b
}

func reply(w http.ResponseWriter, code int, body []byte) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(code)
	_, _ = w.Write(body)
}

func (s *Server) count(outcome string) {
	s.metrics.Inc(svc.MetricID("requests_total", "box", s.box, "outcome", outcome), 1)
}

func fnv64a(s string) uint64 {
	h := fnv.New64a()
	_, _ = h.Write([]byte(s))
	return h.Sum64()
}

func (s *Server) pay(w http.ResponseWriter, r *http.Request) {
	key := r.Header.Get("Idempotency-Key")
	if !keyRE.MatchString(key) {
		reply(w, http.StatusBadRequest, errorBody("invalid_request_error", "invalid_idempotency_key"))
		return
	}
	var req payReq
	if err := svc.DecodeJSON(w, r, &req); err != nil {
		reply(w, http.StatusBadRequest, errorBody("invalid_request_error", "invalid_body"))
		return
	}

	s.mu.Lock()
	if e := s.st.byKey[key]; e != nil {
		code, body, done, same := e.code, e.body, e.done, e.req == req
		s.mu.Unlock()
		switch {
		case !same:
			reply(w, http.StatusBadRequest, errorBody("idempotency_error", "idempotency_key_reuse"))
		case !done:
			reply(w, http.StatusConflict, errorBody("idempotency_error", "concurrent_request"))
		default:
			s.count("replay")
			reply(w, code, body)
		}
		return
	}
	cfg, seed := s.cfg, s.seed
	e := s.st.add(key, req, time.Now().UnixNano())
	s.mu.Unlock()

	// Outcome: draw latency, u1, u2, u3 from PCG(seed, fnv64a(key)) in that order, then sleep.
	rng := rand.New(rand.NewPCG(seed, fnv64a(key))) //nolint:gosec // outcomes must be deterministic per (seed, key), not secret
	latency := cfg.Latency.Sample(rng)
	u1, u2, u3 := rng.Float64(), rng.Float64(), rng.Float64()
	time.Sleep(latency)

	var code int
	var body []byte
	var status string
	switch {
	case u1 < cfg.ErrorProb:
		code, body, status = http.StatusInternalServerError, errorBody("api_error", ""), "failed"
	case u2 < cfg.FailProb:
		code, body, status = http.StatusPaymentRequired, errorBody("card_error", "card_declined"), "declined"
	default:
		code, status = http.StatusOK, "captured"
		body, _ = json.Marshal(map[string]any{"id": e.payID(), "status": status, "order": req.Order, "amount": req.Amount})
	}
	s.mu.Lock()
	e.code, e.body, e.status, e.done = code, body, status, true
	s.mu.Unlock()
	s.count(map[string]string{"captured": "captured", "declined": "declined", "failed": "error"}[status])

	if status == "captured" && u3 < cfg.UnknownProb {
		if hj, ok := w.(http.Hijacker); ok {
			if c, _, err := hj.Hijack(); err == nil {
				_ = c.Close()
			}
		}
		return
	}
	reply(w, code, body)
}

func (s *Server) snapshot(w http.ResponseWriter, _ *http.Request) {
	type rec struct {
		ID      string `json:"id"`
		Order   uint64 `json:"order"`
		Buyer   uint32 `json:"buyer"`
		Key     string `json:"key"`
		Status  string `json:"status"`
		Created int64  `json:"created_unix_ns"`
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	out := struct {
		Payments []rec `json:"payments"`
		Inflight int   `json:"inflight"`
	}{Payments: []rec{}, Inflight: s.st.inflight()}
	for _, e := range s.st.list {
		if e.done {
			out.Payments = append(out.Payments, rec{e.payID(), e.req.Order, e.req.Buyer, e.key, e.status, e.created})
		}
	}
	svc.WriteJSON(w, http.StatusOK, out)
}

func (s *Server) reset(w http.ResponseWriter, r *http.Request) {
	var req struct {
		Seed string `json:"seed"`
	}
	if err := svc.DecodeJSON(w, r, &req); err != nil || !seedRE.MatchString(req.Seed) {
		reply(w, http.StatusBadRequest, errorBody("invalid_request_error", "invalid_seed"))
		return
	}
	seed, _ := strconv.ParseUint(req.Seed, 16, 64) // seedRE guarantees 16 hex digits
	s.mu.Lock()
	s.seed, s.st = seed, newStore()
	s.mu.Unlock()
	s.metrics.Reset()
	svc.WriteJSON(w, http.StatusOK, map[string]string{"status": "ok"})
}

func (s *Server) config(w http.ResponseWriter, r *http.Request) {
	var req struct {
		FailProb    *float64   `json:"fail_prob"`
		ErrorProb   *float64   `json:"error_prob"`
		UnknownProb *float64   `json:"unknown_outcome_prob"`
		Latency     *dist.Dist `json:"latency"`
	}
	if err := svc.DecodeJSON(w, r, &req); err != nil {
		reply(w, http.StatusBadRequest, errorBody("invalid_request_error", "invalid_body"))
		return
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	next := s.cfg
	if req.FailProb != nil {
		next.FailProb = *req.FailProb
	}
	if req.ErrorProb != nil {
		next.ErrorProb = *req.ErrorProb
	}
	if req.UnknownProb != nil {
		next.UnknownProb = *req.UnknownProb
	}
	if req.Latency != nil {
		next.Latency = *req.Latency
	}
	if err := next.validateProbs(); err != nil {
		reply(w, http.StatusBadRequest, errorBody("invalid_request_error", "invalid_config"))
		return
	}
	s.cfg = next
	svc.WriteJSON(w, http.StatusOK, map[string]string{"status": "ok"})
}
