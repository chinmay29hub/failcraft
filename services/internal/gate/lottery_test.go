package gate

import (
	"maps"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/chinmay29hub/failcraft/services/internal/svc"
)

func testLottery(t *testing.T, tokens uint32, dedupe bool, delay time.Duration) *Lottery {
	t.Helper()
	gate, err := NewLottery(LotteryConfig{
		EntryWindowMS: 100, Tokens: tokens, Dedupe: dedupe, TokenTTLMS: 2000, Notify: constantDelay(delay),
	}, "lottery", svc.NewMetrics())
	if err != nil {
		t.Fatal(err)
	}
	return gate
}

func TestLotteryDrawIsSeededAndBounded(t *testing.T) {
	draw := func(seed uint64, reverse bool) map[uint32]int64 {
		policy := testLottery(t, 15, true, 0)
		policy.Reset(RunConfig{Seed: seed})
		for buyer := range uint32(100) {
			if reverse {
				buyer = 99 - buyer
			}
			policy.Decide(Visit{Buyer: buyer, Bot: buyer%2 == 0})
		}
		policy.Advance(int64(100 * time.Millisecond))
		policy.Advance(int64(200 * time.Millisecond))
		if len(policy.winners) != 15 {
			t.Fatalf("winners = %d, want 15", len(policy.winners))
		}
		counts := policy.metrics.Drain().Counters
		issued := counts[svc.MetricID("tokens_issued_total", "box", "lottery", "who", "human")] +
			counts[svc.MetricID("tokens_issued_total", "box", "lottery", "who", "bot")]
		if issued != 15 || counts[svc.MetricID("losers_total", "box", "lottery")] != 85 {
			t.Fatalf("unexpected draw metrics: %v", counts)
		}
		return policy.winners
	}
	a := draw(9, false)
	if !maps.Equal(a, draw(9, false)) || maps.Equal(a, draw(10, false)) || maps.Equal(a, draw(9, true)) {
		t.Fatal("unexpected seeded draws")
	}
}

func TestLotteryDedupe(t *testing.T) {
	for _, tt := range []struct {
		dedupe bool
		want   int
	}{{true, 1}, {false, 5}} {
		policy := testLottery(t, 4, tt.dedupe, 0)
		for range 5 {
			policy.Decide(Visit{Buyer: 7})
		}
		if got := len(policy.entries); got != tt.want {
			t.Fatalf("dedupe=%v entries = %d, want %d", tt.dedupe, got, tt.want)
		}
		policy.Advance(int64(100 * time.Millisecond))
		if len(policy.winners) != 1 {
			t.Fatalf("duplicate buyer received %d tokens", len(policy.winners))
		}
	}
}

func TestLotteryTokenSingleBuyer(t *testing.T) {
	origin := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Header.Get("Cookie") != "" {
			t.Error("lottery cookie reached the origin")
		}
		svc.WriteJSON(w, http.StatusOK, map[string]string{"outcome": "ok"})
	}))
	defer origin.Close()
	policy, err := NewLottery(LotteryConfig{
		EntryWindowMS: 10_000, Tokens: 2, Dedupe: true, TokenTTLMS: 200_000, Notify: constantDelay(100 * time.Second),
	}, "lottery", svc.NewMetrics())
	if err != nil {
		t.Fatal(err)
	}
	lottery, err := New(Config{BoxID: "lottery", Kind: "lottery", Upstream: origin.URL}, make([]byte, 32), policy, policy.metrics)
	if err != nil {
		t.Fatal(err)
	}
	lotteryServer := httptest.NewServer(lottery.Handler())
	defer lotteryServer.Close()
	metrics := svc.NewMetrics()
	filterPolicy, err := NewBotFilter(BotFilterConfig{
		InspectTime: constantDelay(0), DetectProb: 1, Action: FilterAction{Kind: "challenge", SolveTime: constantDelay(0)},
	}, "filter", metrics)
	if err != nil {
		t.Fatal(err)
	}
	filter, err := New(Config{BoxID: "filter", Kind: "bot_filter", Upstream: lotteryServer.URL}, make([]byte, 32), filterPolicy, metrics)
	if err != nil {
		t.Fatal(err)
	}
	h := filter.Handler()
	runAdmin(t, h, "/admin/start", "")
	runAdmin(t, lottery.Handler(), "/admin/start", "")

	checkout := func(buyer string, ticket *http.Cookie) *httptest.ResponseRecorder {
		req := httptest.NewRequestWithContext(t.Context(), http.MethodPost, "/checkout", strings.NewReader(`{"buyer":`+buyer+`}`))
		if ticket != nil {
			req.AddCookie(ticket)
		}
		if buyer == "1" {
			req.Header.Set("Failcraft-Actor", "bot")
		}
		out := httptest.NewRecorder()
		h.ServeHTTP(out, req)
		return out
	}
	moveClock := func(offset time.Duration) {
		lottery.mu.Lock()
		lottery.started = time.Now().Add(-offset)
		lottery.mu.Unlock()
	}
	if out := checkout("1", nil); out.Code != http.StatusForbidden {
		t.Fatalf("unsolved bot challenge = %d %s", out.Code, out.Body)
	}
	runAdmin(t, h, "/admin/reset", `{"seed":9,"bot_solve_prob":1}`)
	runAdmin(t, h, "/admin/start", "")
	first := responseTicket(t, checkout("1", nil))
	responseTicket(t, checkout("2", nil))
	moveClock(10 * time.Second)
	waiting := checkout("1", first)
	if waiting.Code != http.StatusAccepted || !strings.Contains(waiting.Body.String(), `"retry_at_ms":110000`) {
		t.Fatalf("notification pending = %d %s", waiting.Code, waiting.Body)
	}
	moveClock(110 * time.Second)
	if out := checkout("2", first); out.Code != http.StatusForbidden {
		t.Fatalf("borrowed ticket = %d %s", out.Code, out.Body)
	}
	for range 2 {
		if out := checkout("1", first); out.Code != http.StatusOK || !strings.Contains(out.Body.String(), `"outcome":"ok"`) {
			t.Fatalf("ticket through filter = %d %s", out.Code, out.Body)
		}
	}
	moveClock(210 * time.Second)
	if out := checkout("1", first); out.Code != http.StatusForbidden {
		t.Fatalf("expired ticket = %d %s", out.Code, out.Body)
	}
	counts := policy.metrics.Drain().Counters
	if counts[policy.requests["entered"]] != 2 || counts[policy.requests["pass"]] != 2 ||
		counts[policy.requests["token_expired"]] != 1 || counts[policy.issuedBot] != 1 || counts[policy.issuedHuman] != 1 {
		t.Fatalf("unexpected lottery outcome counts: %v", counts)
	}
}

func TestLotteryLateEntrantNotSelected(t *testing.T) {
	policy := testLottery(t, 1, true, 0)
	now := int64(100 * time.Millisecond)
	policy.Advance(now)
	out := policy.Decide(Visit{Buyer: 7, NowNS: now})
	body, ok := out.Body.(map[string]string)
	if out.Status != http.StatusOK || out.Pass || !ok || body["outcome"] != "not_selected" {
		t.Fatalf("late entrant = %+v", out)
	}
}
