package fakepay

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"time"

	"github.com/chinmay29hub/failcraft/services/internal/svc"
)

// deliveryTimeout bounds one webhook copy; a copy is delivered once and never retried, as in the model.
const deliveryTimeout = 5 * time.Second

// after runs fn under s.mu once d has passed, unless a reset came first. A counted item shows in the
// snapshot's "scheduled" until it runs. Caller holds s.mu.
func (s *Server) after(d time.Duration, counted bool, fn func()) {
	gen := s.gen
	if counted {
		s.scheduled++
	}
	var t *time.Timer
	t = time.AfterFunc(d, func() {
		s.mu.Lock()
		defer s.mu.Unlock()
		if s.gen != gen {
			return
		}
		delete(s.timers, t)
		if counted {
			s.scheduled--
		}
		fn()
	})
	s.timers[t] = struct{}{}
}

// stopAll cancels every timer of the current generation. Caller holds s.mu.
func (s *Server) stopAll() {
	for t := range s.timers {
		t.Stop()
	}
	s.timers = map[*time.Timer]struct{}{}
	s.gen++
	s.scheduled = 0
}

// changed applies the side effects of e's new status (D8); draws continue e's stream. Caller holds s.mu.
func (s *Server) changed(e *entry) {
	cfg := s.cfg
	switch e.status {
	case "pending":
		settle := cfg.Pending.Settle.Sample(e.rng)
		fail := e.rng.Float64() < cfg.Pending.SettleFailProb
		s.after(settle, true, func() {
			if e.status != "pending" {
				return
			}
			switch {
			case fail:
				e.status = "declined"
			case e.req.CaptureMethod == "manual":
				e.status = "authorized"
			default:
				e.status = "captured"
			}
			s.changed(e)
		})
	case "authorized":
		if cfg.Capture.Kind == "delayed" {
			s.after(time.Duration(cfg.Capture.AutoVoidMs)*time.Millisecond, false, func() {
				if e.status == "authorized" {
					e.status = "voided" // no money moved: no event
				}
			})
		}
	case "declined":
		if cfg.Webhooks.Kind == "on" && e.rng.Float64() < cfg.Webhooks.LateAuthProb {
			s.after(cfg.Webhooks.LateAuthDelay.Sample(e.rng), true, func() {
				if e.status == "declined" {
					e.status = "captured"
					s.changed(e)
				}
			})
		}
		s.emit(e)
	case "captured", "refunded":
		s.emit(e)
	}
}

// emit sends payment.<status> after a delay sample, and a second copy with its own delay with probability
// duplicate_prob. Caller holds s.mu.
func (s *Server) emit(e *entry) {
	w := s.cfg.Webhooks
	if w.Kind != "on" {
		return
	}
	ev := &event{id: fmt.Sprintf("evt_%d", len(s.st.events)+1), typ: "payment." + e.status, payID: e.payID(), copies: 1}
	ev.body, _ = json.Marshal(struct { // flat strings and ints cannot fail
		ID      string  `json:"id"`
		Type    string  `json:"type"`
		Payment payment `json:"payment"`
	}{ev.id, ev.typ, e.payment()})
	s.st.events = append(s.st.events, ev)
	delays := []time.Duration{w.Delay.Sample(e.rng)}
	if e.rng.Float64() < w.DuplicateProb {
		delays = append(delays, w.Delay.Sample(e.rng))
		ev.copies = 2
	}
	url, gen := s.cfg.WebhookURL, s.gen
	for _, d := range delays {
		s.scheduled++ // until the delivery finishes
		s.after(d, false, func() {
			s.metrics.Inc(svc.MetricID("webhooks_total", "box", s.box), 1)
			go s.deliver(gen, url, ev)
		})
	}
}

// deliver posts one copy; a reset during the delivery means it records nothing.
func (s *Server) deliver(gen uint64, url string, ev *event) {
	ok := s.post(url, ev.body)
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.gen != gen {
		return
	}
	s.scheduled--
	ev.delivered = ev.delivered || ok
}

func (s *Server) post(url string, body []byte) bool {
	ctx, cancel := context.WithTimeout(context.Background(), deliveryTimeout)
	defer cancel()
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, url, bytes.NewReader(body))
	if err != nil {
		return false
	}
	req.Header.Set("Content-Type", "application/json")
	resp, err := s.hooks.Do(req)
	if err != nil {
		return false
	}
	_, _ = io.Copy(io.Discard, io.LimitReader(resp.Body, 1<<16))
	_ = resp.Body.Close()
	return resp.StatusCode >= 200 && resp.StatusCode < 300
}
