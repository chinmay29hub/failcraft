package checkout

import (
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"time"
)

const (
	sqlClaim  = `INSERT INTO idempotency_keys (key, status) VALUES ($1, 'in_flight') ON CONFLICT DO NOTHING`
	sqlPeek   = `SELECT status, coalesce(http_status, 0), body FROM idempotency_keys WHERE key = $1`
	sqlDone   = `UPDATE idempotency_keys SET status = 'done', http_status = $2, body = $3 WHERE key = $1`
	sqlForget = `DELETE FROM idempotency_keys WHERE key = $1`
)

// claim takes key for this request (owner) or waits for its owner (P2a D8): a done key replays its
// stored reply; an in-flight key is polled every 5 ms, thread held, for at most db_timeout_ms +
// payment timeout_ms. When not the owner, respond with (status, rep).
func (s *Server) claim(ctx context.Context, key string) (owner bool, status int, rep reply) {
	c, cancel := context.WithTimeout(ctx, s.dbTimeout)
	owned, err := s.side.claim(c, key)
	cancel()
	if err != nil {
		return false, http.StatusServiceUnavailable, reply{Outcome: "error", Code: codeOf(err)}
	}
	if owned {
		return true, 0, reply{}
	}
	wait := s.dbTimeout
	if p := s.cfg.Payment; p != nil {
		wait += time.Duration(p.TimeoutMS) * time.Millisecond
	}
	deadline := time.Now().Add(wait)
	for {
		c, cancel := context.WithTimeout(ctx, s.dbTimeout)
		st, status, body, err := s.side.peek(c, key)
		cancel()
		switch {
		case errors.Is(err, errNoRow): // the owner failed and deleted it
			return false, http.StatusServiceUnavailable, reply{Outcome: "error", Code: "idempotency_owner_failed"}
		case err != nil:
			return false, http.StatusServiceUnavailable, reply{Outcome: "error", Code: codeOf(err)}
		case st == "done":
			if err := json.Unmarshal(body, &rep); err != nil {
				return false, http.StatusServiceUnavailable, reply{Outcome: "error", Code: "internal"}
			}
			return false, status, rep
		}
		if time.Now().After(deadline) {
			return false, http.StatusServiceUnavailable, reply{Outcome: "error", Code: "timeout"}
		}
		time.Sleep(5 * time.Millisecond)
	}
}

// finish preserves business outcomes and unconfirmed claims to replay. A definite failure forgets
// the key so the next attempt can re-execute (P2a D8).
func (s *Server) finish(key string, status int, rep reply) {
	_ = s.land(func(c context.Context) error {
		if rep.Outcome != "error" || unconfirmedClaim(rep.Code) {
			body, _ := json.Marshal(rep) // a flat struct of strings and ints cannot fail
			return s.side.done(c, key, status, body)
		}
		return s.side.forget(c, key)
	})
}
