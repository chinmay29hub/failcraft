package gate

import (
	"net/http"
	"testing"
	"time"

	"github.com/chinmay29hub/failcraft/services/internal/dist"
	"github.com/chinmay29hub/failcraft/services/internal/svc"
)

func constantDelay(delay time.Duration) dist.Dist {
	return dist.Dist{Kind: "constant", Ns: uint64(delay)} //nolint:gosec // test durations are nonnegative
}

func TestBotFilterActions(t *testing.T) {
	const inspect = 5 * time.Millisecond
	const solve = 20 * time.Millisecond
	for _, tt := range []struct {
		name, outcome     string
		bot, pass         bool
		abandon, botSolve float64
		wantDelay         time.Duration
	}{
		{name: "deny", outcome: "deny", bot: true, wantDelay: inspect},
		{name: "allow human", outcome: "pass", pass: true, wantDelay: inspect},
		{name: "tarpit", outcome: "tarpit", bot: true, pass: true, wantDelay: inspect + 10*time.Millisecond},
		{name: "human solves", outcome: "challenge", pass: true, wantDelay: inspect + solve},
		{name: "human abandons", outcome: "challenge", abandon: 1, wantDelay: inspect},
		{name: "bot solves", outcome: "challenge", bot: true, pass: true, botSolve: 1, wantDelay: inspect},
		{name: "bot fails", outcome: "challenge", bot: true, wantDelay: inspect},
	} {
		t.Run(tt.name, func(t *testing.T) {
			action := FilterAction{Kind: tt.outcome}
			cfg := BotFilterConfig{InspectTime: constantDelay(inspect), DetectProb: 1, FalsePositiveProb: 1}
			switch tt.outcome {
			case "pass":
				action.Kind = "deny"
				cfg.FalsePositiveProb = 0
			case "tarpit":
				action.DelayMS = 10
			case "challenge":
				action.AbandonProb, action.SolveTime = tt.abandon, constantDelay(solve)
			}
			cfg.Action = action
			metrics := svc.NewMetrics()
			filter, err := NewBotFilter(cfg, "filter", metrics)
			if err != nil {
				t.Fatal(err)
			}
			filter.Reset(RunConfig{Seed: 5, BotSolveProb: tt.botSolve})
			req := Visit{Buyer: 8, Bot: tt.bot}
			out := filter.Decide(req)
			if out.Pass != tt.pass || out.Delay != tt.wantDelay || (!out.Pass && out.Status != http.StatusForbidden) {
				t.Fatalf("decision = %+v, want pass=%v delay=%v", out, tt.pass, tt.wantDelay)
			}
			counts := metrics.Drain().Counters
			if counts[svc.MetricID("requests_total", "box", "filter", "outcome", tt.outcome)] != 1 {
				t.Fatalf("unexpected outcome counters: %v", counts)
			}
			if !out.Pass {
				who := "human"
				if tt.bot {
					who = "bot"
				}
				if counts[svc.MetricID("blocked_total", "box", "filter", "who", who)] != 1 ||
					(tt.abandon == 1 && counts[svc.MetricID("abandoned_total", "box", "filter")] != 1) {
					t.Fatalf("unexpected reject counters: %v", counts)
				}
			}
			if out.Pass && tt.outcome == "challenge" {
				if retry := filter.Decide(req); !retry.Pass || retry.Delay != inspect {
					t.Fatalf("cleared challenge repeated: %+v", retry)
				}
			}
		})
	}
}
