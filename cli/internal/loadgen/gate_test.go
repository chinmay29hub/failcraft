package loadgen

import (
	"errors"
	"net/http"
	"sync/atomic"
	"testing"
	"time"

	"github.com/chinmay29hub/failcraft/cli/internal/engine"
)

func TestGeneratorPollsUntilAdmitted(t *testing.T) {
	var requests atomic.Int32
	s := newServer(t, func(w http.ResponseWriter, r *http.Request, buyer int) {
		n := requests.Add(1)
		if n == 1 {
			http.SetCookie(w, &http.Cookie{Name: gateCookieName, Value: "queued-token"})
		} else if c, err := r.Cookie(gateCookieName); err != nil || c.Value != "queued-token" {
			t.Errorf("poll %d cookie = %v, %v", n, c, err)
		}
		if n < 3 {
			respond(w, 202, `{"outcome":"queued","poll_after_ms":20}`)
			return
		}
		okHandler(w, r, buyer)
	})
	res, err := Run(t.Context(), []engine.BuyerPlan{plan(0, 0)}, cfg(s.URL), time.Now().Add(25*time.Millisecond), nil)
	if err != nil || len(res.Ledger) != 3 {
		t.Fatalf("ledger = %+v, err = %v", res.Ledger, err)
	}
	first, second, third := res.Ledger[0], res.Ledger[1], res.Ledger[2]
	if first.Kind != engine.KindFirst || second.Kind != engine.KindPoll || third.Kind != engine.KindPoll ||
		first.Outcome != engine.OutcomeQueued || second.Outcome != engine.OutcomeQueued || third.Outcome != engine.OutcomeOK {
		t.Fatalf("unexpected poll chain: %+v", res.Ledger)
	}
	if second.IntendedNs != first.DoneNs+20*ms || third.IntendedNs != second.DoneNs+20*ms || third.Attempt != 0 || third.Key != first.Key {
		t.Errorf("polls changed timing or intent: %+v", res.Ledger)
	}
}

func TestGeneratorPatienceAndEnd(t *testing.T) {
	s := newServer(t, func(w http.ResponseWriter, _ *http.Request, _ int) {
		respond(w, 202, `{"outcome":"queued","poll_after_ms":30}`)
	})
	for _, tc := range []struct {
		name     string
		patience uint64
		end      time.Duration
	}{
		{"patience", 55 * ms, 0},
		{"end", 0, 55 * time.Millisecond},
	} {
		t.Run(tc.name, func(t *testing.T) {
			p := plan(0, 0)
			if tc.patience != 0 {
				p.PatienceNs = &tc.patience
			}
			config := cfg(s.URL)
			config.End = tc.end
			res, err := Run(t.Context(), []engine.BuyerPlan{p}, config, time.Now().Add(25*time.Millisecond), nil)
			if err != nil || len(res.Ledger) == 0 || len(res.Ledger) > 2 {
				t.Fatalf("ledger = %+v, err = %v", res.Ledger, err)
			}
			last := res.Ledger[len(res.Ledger)-1]
			if last.DoneNs+30*ms < max(tc.patience, nanos(tc.end)) {
				t.Errorf("stopped early after %+v", last)
			}
		})
	}
}

func TestGeneratorEnteredWaitsForDraw(t *testing.T) {
	var lotteryRequests atomic.Int32
	s := newServer(t, func(w http.ResponseWriter, _ *http.Request, buyer int) {
		switch {
		case buyer == 1:
			respond(w, 403, `{"outcome":"blocked"}`)
		case lotteryRequests.Add(1) == 1:
			respond(w, 202, `{"outcome":"entered","retry_at_ms":200}`)
		default:
			respond(w, 200, `{"outcome":"not_selected"}`)
		}
	})
	res, err := Run(t.Context(), []engine.BuyerPlan{plan(0, 0), plan(1, 30*ms)}, cfg(s.URL), time.Now().Add(25*time.Millisecond), nil)
	if err != nil || len(res.Ledger) != 3 {
		t.Fatalf("ledger = %+v, err = %v", res.Ledger, err)
	}
	for _, entry := range res.Ledger {
		if entry.Outcome == engine.OutcomeNotDrawn && entry.Kind == engine.KindPoll && entry.IntendedNs == 200*ms {
			return
		}
	}
	t.Fatalf("no lottery poll at the draw time: %+v", res.Ledger)
}

func TestDirectPlanSkipsGates(t *testing.T) {
	check := func(expected int, actor, score string) func(http.ResponseWriter, *http.Request, int) {
		return func(w http.ResponseWriter, r *http.Request, buyer int) {
			if buyer != expected || r.Header.Get("Failcraft-Actor") != actor || r.Header.Get("Failcraft-Bot-Score") != score {
				t.Errorf("buyer %d got actor %q and score %q on the wrong route", buyer, r.Header.Get("Failcraft-Actor"), r.Header.Get("Failcraft-Bot-Score"))
			}
			okHandler(w, r, buyer)
		}
	}
	target := newServer(t, check(0, "human", "0"))
	origin := newServer(t, check(1, "bot", "100"))
	config := cfg(target.URL)
	config.Origin = origin.URL
	direct := plan(1, 0)
	direct.Direct, direct.Bot, direct.BotScore = true, true, 100
	res, err := Run(t.Context(), []engine.BuyerPlan{plan(0, 0), direct}, config, time.Now().Add(25*time.Millisecond), nil)
	if err != nil || len(res.Ledger) != 2 {
		t.Fatalf("ledger = %+v, err = %v", res.Ledger, err)
	}
}

func TestLedgerCapFailsLoudly(t *testing.T) {
	s := newServer(t, func(w http.ResponseWriter, _ *http.Request, _ int) {
		respond(w, 202, `{"outcome":"queued","poll_after_ms":1}`)
	})
	config := cfg(s.URL)
	config.ledgerLimit = 3
	res, err := Run(t.Context(), []engine.BuyerPlan{plan(0, 0)}, config, time.Now().Add(25*time.Millisecond), nil)
	if !errors.Is(err, ErrLedgerFull) || res.Sent != 3 {
		t.Fatalf("sent %d, got %v, want %v after exactly three sends", res.Sent, err, ErrLedgerFull)
	}
}
