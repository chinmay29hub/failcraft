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
	"net/url"
	"regexp"
	"strconv"
	"sync"
	"time"

	"github.com/chinmay29hub/failcraft/services/internal/dist"
	"github.com/chinmay29hub/failcraft/services/internal/svc"
)

type Config struct {
	BoxID       string    `json:"box_id,omitempty"` // omitted from GET /admin/config
	Latency     dist.Dist `json:"latency"`
	FailProb    float64   `json:"fail_prob"`            // -> 402 card_declined
	ErrorProb   float64   `json:"error_prob"`           // -> 500 api_error
	UnknownProb float64   `json:"unknown_outcome_prob"` // capture, then drop the connection without a response
	// P2b's async knobs (B1); the zero value of each is P6a's behaviour.
	RateLimitPerS uint32   `json:"rate_limit_per_s"` // token bucket on new payments -> 429 rate_limited; 0 = off
	Capture       Capture  `json:"capture"`
	Pending       Pending  `json:"pending"`
	Webhooks      Webhooks `json:"webhooks"`
	WebhookURL    string   `json:"webhook_url,omitempty"` // required exactly when webhooks are on
}

// Capture is {"kind":"immediate"} or {"kind":"delayed","after_ms","auto_void_ms"}; after_ms is checkout's.
type Capture struct {
	Kind       string `json:"kind"`
	AfterMs    uint32 `json:"after_ms"`
	AutoVoidMs uint32 `json:"auto_void_ms"`
}

// Pending is {"kind":"off"} or {"kind":"on","prob","settle","settle_fail_prob","status_check"}; status_check is checkout's.
type Pending struct {
	Kind           string      `json:"kind"`
	Prob           float64     `json:"prob"`
	Settle         dist.Dist   `json:"settle"`
	SettleFailProb float64     `json:"settle_fail_prob"`
	StatusCheck    StatusCheck `json:"status_check"`
}

type StatusCheck struct {
	FirstAfterMs uint32 `json:"first_after_ms"`
	IntervalMs   uint32 `json:"interval_ms"`
	MaxChecks    uint32 `json:"max_checks"`
}

// Webhooks is {"kind":"off"} or {"kind":"on","delay","duplicate_prob","late_auth_prob","late_auth_delay"}.
type Webhooks struct {
	Kind          string    `json:"kind"`
	Delay         dist.Dist `json:"delay"`
	DuplicateProb float64   `json:"duplicate_prob"`
	LateAuthProb  float64   `json:"late_auth_prob"`
	LateAuthDelay dist.Dist `json:"late_auth_delay"`
}

// decodeUnion decodes b strictly into w (pointer fields), then requires kind to be one of kinds and exactly
// that kind's fields (by JSON name) to be present.
func decodeUnion(name string, b []byte, w any, kinds map[string][]string) (string, error) {
	var fields map[string]json.RawMessage
	if err := json.Unmarshal(b, &fields); err != nil {
		return "", fmt.Errorf("%s: %w", name, err)
	}
	dec := json.NewDecoder(bytes.NewReader(b))
	dec.DisallowUnknownFields()
	if err := dec.Decode(w); err != nil {
		return "", fmt.Errorf("%s: %w", name, err)
	}
	var kind string
	_ = json.Unmarshal(fields["kind"], &kind)
	want, ok := kinds[kind]
	if !ok {
		return "", fmt.Errorf("%s: unknown kind %q", name, kind)
	}
	if len(fields) != len(want)+1 {
		return "", fmt.Errorf("%s %s: needs exactly the fields %v", name, kind, want)
	}
	for _, f := range want {
		if _, ok := fields[f]; !ok {
			return "", fmt.Errorf("%s %s: needs exactly the fields %v", name, kind, want)
		}
	}
	return kind, nil
}

func (c *Capture) UnmarshalJSON(b []byte) error {
	type plain Capture
	var p plain
	kind, err := decodeUnion("capture", b, &p, map[string][]string{"immediate": nil, "delayed": {"after_ms", "auto_void_ms"}})
	if err == nil {
		*c = Capture(p)
		c.Kind = kind
	}
	return err
}

func (c Capture) MarshalJSON() ([]byte, error) {
	if c.Kind != "delayed" {
		return []byte(`{"kind":"immediate"}`), nil
	}
	type plain Capture
	return json.Marshal(plain(c))
}

func (p *Pending) UnmarshalJSON(b []byte) error {
	type plain Pending
	var q plain
	kind, err := decodeUnion("pending", b, &q, map[string][]string{"off": nil, "on": {"prob", "settle", "settle_fail_prob", "status_check"}})
	if err == nil {
		*p = Pending(q)
		p.Kind = kind
	}
	return err
}

func (p Pending) MarshalJSON() ([]byte, error) {
	if p.Kind != "on" {
		return []byte(`{"kind":"off"}`), nil
	}
	type plain Pending
	return json.Marshal(plain(p))
}

func (h *Webhooks) UnmarshalJSON(b []byte) error {
	type plain Webhooks
	var q plain
	kind, err := decodeUnion("webhooks", b, &q, map[string][]string{"off": nil, "on": {"delay", "duplicate_prob", "late_auth_prob", "late_auth_delay"}})
	if err == nil {
		*h = Webhooks(q)
		h.Kind = kind
	}
	return err
}

func (h Webhooks) MarshalJSON() ([]byte, error) {
	if h.Kind != "on" {
		return []byte(`{"kind":"off"}`), nil
	}
	type plain Webhooks
	return json.Marshal(plain(h))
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
	return c, c.validate()
}

func (c Config) validate() error {
	probs := map[string]float64{"fail_prob": c.FailProb, "error_prob": c.ErrorProb, "unknown_outcome_prob": c.UnknownProb}
	if c.Pending.Kind == "on" {
		probs["pending.prob"], probs["pending.settle_fail_prob"] = c.Pending.Prob, c.Pending.SettleFailProb
	}
	if c.Webhooks.Kind == "on" {
		probs["webhooks.duplicate_prob"], probs["webhooks.late_auth_prob"] = c.Webhooks.DuplicateProb, c.Webhooks.LateAuthProb
	}
	for name, p := range probs {
		if !(p >= 0 && p <= 1) {
			return fmt.Errorf("fakepay config: %s %v is not in [0,1]", name, p)
		}
	}
	if c.Capture.Kind == "delayed" && (c.Capture.AfterMs == 0 || c.Capture.AutoVoidMs == 0) {
		return fmt.Errorf("fakepay config: capture.after_ms and capture.auto_void_ms must be positive")
	}
	if (c.Webhooks.Kind == "on") != (c.WebhookURL != "") {
		return fmt.Errorf("fakepay config: webhook_url is required exactly when webhooks are on")
	}
	if c.WebhookURL != "" {
		u, err := url.Parse(c.WebhookURL)
		if err != nil || (u.Scheme != "http" && u.Scheme != "https") || u.Host == "" {
			return fmt.Errorf("fakepay config: webhook_url must be an http(s) URL")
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
	hooks   *http.Client // webhook deliveries; tests swap the Transport

	// rate_limit_per_s token bucket; a zero bucketAt means full
	tokens   float64
	bucketAt time.Time

	// the dispatcher (webhook.go): a reset stops every timer and bumps gen, so older work records nothing
	gen       uint64
	timers    map[*time.Timer]struct{}
	scheduled int // settles, late authorisations and webhook copies outstanding
}

func New(cfg Config) *Server {
	return &Server{
		box: cfg.BoxID, cfg: cfg, st: newStore(), metrics: svc.NewMetrics(), timers: map[*time.Timer]struct{}{},
		hooks: &http.Client{CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }},
	}
}

func (s *Server) Handler() http.Handler {
	mux := http.NewServeMux()
	mux.HandleFunc("POST /v1/payments", s.pay)
	mux.HandleFunc("GET /v1/payments", s.listByOrder)
	mux.HandleFunc("GET /v1/payments/{id}", s.get)
	mux.HandleFunc("POST /v1/payments/{id}/capture", s.transition("capture", "authorized", "captured"))
	mux.HandleFunc("POST /v1/payments/{id}/refund", s.transition("refund", "captured", "refunded"))
	mux.HandleFunc("GET /admin/snapshot", s.snapshot)
	mux.HandleFunc("POST /admin/reset", s.reset)
	mux.HandleFunc("GET /admin/config", s.getConfig)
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

// allow takes a token from the rate_limit_per_s bucket (capacity rate_limit_per_s, refilled continuously).
// Caller holds s.mu.
func (s *Server) allow(now time.Time) bool {
	rate := float64(s.cfg.RateLimitPerS)
	if rate == 0 {
		return true
	}
	if s.bucketAt.IsZero() {
		s.tokens = rate
	} else {
		s.tokens = min(rate, s.tokens+now.Sub(s.bucketAt).Seconds()*rate)
	}
	s.bucketAt = now
	if s.tokens < 1 {
		return false
	}
	s.tokens--
	return true
}

func (s *Server) pay(w http.ResponseWriter, r *http.Request) {
	key := r.Header.Get("Idempotency-Key")
	if !keyRE.MatchString(key) {
		reply(w, http.StatusBadRequest, errorBody("invalid_request_error", "invalid_idempotency_key"))
		return
	}
	var req payReq
	if err := svc.DecodeJSON(w, r, &req); err != nil || (req.CaptureMethod != "" && req.CaptureMethod != "automatic" && req.CaptureMethod != "manual") {
		reply(w, http.StatusBadRequest, errorBody("invalid_request_error", "invalid_body"))
		return
	}
	if req.CaptureMethod == "automatic" {
		req.CaptureMethod = "" // the fingerprint treats both spellings alike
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
	if !s.allow(time.Now()) { // a 429 is never stored: the same key may succeed later
		s.mu.Unlock()
		s.count("rate_limited")
		reply(w, http.StatusTooManyRequests, errorBody("invalid_request_error", "rate_limited"))
		return
	}
	cfg, seed, gen := s.cfg, s.seed, s.gen
	e := s.st.add(key, req, time.Now().UnixNano())
	s.mu.Unlock()

	// Outcome: draw latency, u1, u2, u3 from PCG(seed, fnv64a(key)) in that order (P6a), then u_pending (D8), then sleep.
	rng := rand.New(rand.NewPCG(seed, fnv64a(key))) //nolint:gosec // outcomes must be deterministic per (seed, key), not secret
	latency := cfg.Latency.Sample(rng)
	u1, u2, u3 := rng.Float64(), rng.Float64(), rng.Float64()
	uPending := rng.Float64()
	time.Sleep(latency)

	var code int
	var status string
	switch {
	case u1 < cfg.ErrorProb:
		code, status = http.StatusInternalServerError, "failed"
	case u2 < cfg.FailProb:
		code, status = http.StatusPaymentRequired, "declined"
	case cfg.Pending.Kind == "on" && uPending < cfg.Pending.Prob:
		code, status = http.StatusAccepted, "pending"
	case req.CaptureMethod == "manual":
		code, status = http.StatusOK, "authorized"
	default:
		code, status = http.StatusOK, "captured"
	}
	var body []byte
	switch code {
	case http.StatusInternalServerError:
		body = errorBody("api_error", "")
	case http.StatusPaymentRequired:
		body = errorBody("card_error", "card_declined")
	default:
		body, _ = json.Marshal(map[string]any{"id": e.payID(), "status": status, "order": req.Order, "amount": req.Amount})
	}
	unknown := code == http.StatusOK && u3 < cfg.UnknownProb
	s.mu.Lock()
	e.code, e.body, e.status, e.rng, e.done = code, body, status, rng, true
	if s.gen == gen { // a reset during the sleep cancels the later state changes
		s.changed(e)
	}
	s.mu.Unlock()
	switch {
	case unknown:
		s.count("unknown")
	case status != "authorized":
		s.count(map[string]string{"captured": "captured", "declined": "declined", "failed": "error", "pending": "pending"}[status])
	}

	if unknown {
		if hj, ok := w.(http.Hijacker); ok {
			if c, _, err := hj.Hijack(); err == nil {
				_ = c.Close()
			}
		}
		return
	}
	reply(w, code, body)
}

// transition handles capture and refund: from -> to, else 400 payment_unexpected_state. An optional
// Idempotency-Key stores the reply (either one) and replays it.
func (s *Server) transition(op, from, to string) http.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) {
		key := r.Header.Get("Idempotency-Key")
		if key != "" && !keyRE.MatchString(key) {
			reply(w, http.StatusBadRequest, errorBody("invalid_request_error", "invalid_idempotency_key"))
			return
		}
		id := r.PathValue("id")
		fingerprint := op + " " + id
		s.mu.Lock()
		e := s.st.byID(id)
		if e == nil {
			s.mu.Unlock()
			reply(w, http.StatusNotFound, errorBody("invalid_request_error", "resource_missing"))
			return
		}
		if o := s.st.ops[key]; key != "" && o != nil {
			s.mu.Unlock()
			if o.fingerprint != fingerprint {
				reply(w, http.StatusBadRequest, errorBody("idempotency_error", "idempotency_key_reuse"))
				return
			}
			s.count("replay")
			reply(w, o.code, o.body)
			return
		}
		latency := s.cfg.Latency.Sample(e.rng) // one latency per call (D8)
		code, body := http.StatusBadRequest, errorBody("invalid_request_error", "payment_unexpected_state")
		if e.status == from {
			e.status = to
			s.changed(e)
			code = http.StatusOK
			body, _ = json.Marshal(e.payment()) // flat strings and ints cannot fail
		}
		if key != "" {
			s.st.ops[key] = &opReply{fingerprint, code, body}
		}
		s.mu.Unlock()
		if code == http.StatusOK {
			s.count(to)
		}
		time.Sleep(latency)
		reply(w, code, body)
	}
}

// get is the status check.
func (s *Server) get(w http.ResponseWriter, r *http.Request) {
	s.mu.Lock()
	defer s.mu.Unlock()
	e := s.st.byID(r.PathValue("id"))
	if e == nil {
		reply(w, http.StatusNotFound, errorBody("invalid_request_error", "resource_missing"))
		return
	}
	svc.WriteJSON(w, http.StatusOK, e.payment())
}

// listByOrder answers GET /v1/payments?order=N with the order's payments in id order.
func (s *Server) listByOrder(w http.ResponseWriter, r *http.Request) {
	order, err := strconv.ParseUint(r.URL.Query().Get("order"), 10, 64)
	if err != nil {
		reply(w, http.StatusBadRequest, errorBody("invalid_request_error", "invalid_order"))
		return
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	out := struct {
		Data []payment `json:"data"`
	}{Data: []payment{}}
	includeInFlight := r.URL.Query().Get("include_in_flight") == "true"
	for _, e := range s.st.list {
		if e.req.Order == order && (e.done || includeInFlight) {
			value := e.payment()
			if !e.done {
				value.Status = "in_flight"
			}
			out.Data = append(out.Data, value)
		}
	}
	svc.WriteJSON(w, http.StatusOK, out)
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
	type hook struct {
		Event     string `json:"event"`
		Type      string `json:"type"`
		Payment   string `json:"payment"`
		Copies    int    `json:"copies"`
		Delivered bool   `json:"delivered"`
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	out := struct {
		Payments  []rec  `json:"payments"`
		Inflight  int    `json:"inflight"`
		Scheduled int    `json:"scheduled"`
		Webhooks  []hook `json:"webhooks"`
	}{Payments: []rec{}, Inflight: s.st.inflight(), Scheduled: s.scheduled, Webhooks: []hook{}}
	for _, e := range s.st.list {
		if e.done {
			out.Payments = append(out.Payments, rec{e.payID(), e.req.Order, e.req.Buyer, e.key, e.status, e.created})
		}
	}
	for _, ev := range s.st.events {
		out.Webhooks = append(out.Webhooks, hook{ev.id, ev.typ, ev.payID, ev.copies, ev.delivered})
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
	s.stopAll()
	s.seed, s.st, s.bucketAt = seed, newStore(), time.Time{}
	s.mu.Unlock()
	s.metrics.Reset()
	svc.WriteJSON(w, http.StatusOK, map[string]string{"status": "ok"})
}

// getConfig returns the current Config without box_id: exactly the body POST /admin/config accepts.
func (s *Server) getConfig(w http.ResponseWriter, _ *http.Request) {
	s.mu.Lock()
	c := s.cfg
	s.mu.Unlock()
	c.BoxID = ""
	svc.WriteJSON(w, http.StatusOK, c)
}

func (s *Server) config(w http.ResponseWriter, r *http.Request) {
	var req struct {
		FailProb      *float64   `json:"fail_prob"`
		ErrorProb     *float64   `json:"error_prob"`
		UnknownProb   *float64   `json:"unknown_outcome_prob"`
		Latency       *dist.Dist `json:"latency"`
		RateLimitPerS *uint32    `json:"rate_limit_per_s"`
		Capture       *Capture   `json:"capture"`
		Pending       *Pending   `json:"pending"`
		Webhooks      *Webhooks  `json:"webhooks"`
		WebhookURL    *string    `json:"webhook_url"`
	}
	if err := svc.DecodeJSON(w, r, &req); err != nil {
		reply(w, http.StatusBadRequest, errorBody("invalid_request_error", "invalid_body"))
		return
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	next := s.cfg
	set(&next.FailProb, req.FailProb)
	set(&next.ErrorProb, req.ErrorProb)
	set(&next.UnknownProb, req.UnknownProb)
	set(&next.Latency, req.Latency)
	set(&next.RateLimitPerS, req.RateLimitPerS)
	set(&next.Capture, req.Capture)
	set(&next.Pending, req.Pending)
	set(&next.Webhooks, req.Webhooks)
	set(&next.WebhookURL, req.WebhookURL)
	if err := next.validate(); err != nil {
		reply(w, http.StatusBadRequest, errorBody("invalid_request_error", "invalid_config"))
		return
	}
	s.cfg = next
	svc.WriteJSON(w, http.StatusOK, map[string]string{"status": "ok"})
}

func set[T any](dst *T, v *T) {
	if v != nil {
		*dst = *v
	}
}
