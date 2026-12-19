//go:build integration

package main

import (
	"context"
	"encoding/json"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/chinmay29hub/failcraft/cli/internal/engine"
	"github.com/chinmay29hub/failcraft/cli/internal/loadgen"
	realrun "github.com/chinmay29hub/failcraft/cli/internal/run"
)

func TestManagedLotteryRunsThroughFilterAndVerifiesAdmission(t *testing.T) {
	s := upAsyncTestStack(t, lotteryTestDesign(t))
	if len(s.deps.Endpoints.Gates) != 2 || s.deps.Endpoints.Entry == "" || s.deps.Endpoints.Entry == s.deps.Endpoints.LB {
		t.Fatal("expected a filter entry and two admission services")
	}
	scenario := json.RawMessage(`{
  "skus":[{"id":"sku-0","stock":2,"per_user_limit":1}],
  "buyers":{"count":2,"arrival":{"kind":"uniform","window_ms":40},"double_click_prob":0,
    "double_click_delay":{"kind":"constant","ns":0},"think_time":{"kind":"constant","ns":0},
    "retry":{"max_attempts":1,"backoff":{"kind":"none"}},"timeout_ms":5000},
  "bots":{"count":1,"accounts_per_bot":1,"attempts_per_account":1,"arrival":{"kind":"spike","window_ms":40},
    "gap":{"kind":"constant","ns":0},"solve_prob":0,"adapt":false},
  "payment_window_ms":60000}`)
	req, err := realrun.BuildRequest(s.state.Design, scenario, "000000000000002a", 2500)
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(t.Context(), 60*time.Second)
	defer cancel()
	_, ledger, err := realrun.Execute(ctx, s.deps, realrun.Options{Request: req, Gen: loadgen.Config{MaxLag: 500 * time.Millisecond}}, func([]json.RawMessage) {})
	if err != nil {
		t.Fatalf("execute lottery: %s", scrubAsyncTestError(s.home, err.Error()))
	}
	outcomes := map[string]int{}
	for _, entry := range ledger {
		outcomes[entry.Outcome]++
	}
	for outcome, want := range map[string]int{engine.OutcomeEntered: 2, engine.OutcomeNotDrawn: 1, engine.OutcomeBlocked: 1, engine.OutcomeOK: 1} {
		if outcomes[outcome] != want {
			t.Errorf("ledger outcomes = %v, want %d %s", outcomes, want, outcome)
		}
	}
	s.assertSettledOrders(t, 1)

	direct, err := http.NewRequestWithContext(ctx, http.MethodPost, s.deps.Endpoints.LB+"/checkout",
		strings.NewReader(`{"buyer":9,"sku":"sku-0","qty":1}`))
	if err != nil {
		t.Fatal(err)
	}
	direct.Header.Set("Idempotency-Key", "admission-missing")
	direct.Header.Set("X-Request-Id", "100")
	direct.Header.Set("X-Attempt", "0")
	direct.Header.Set("Content-Type", "application/json")
	resp, err := s.deps.HTTP.Do(direct)
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = resp.Body.Close() }()
	if resp.StatusCode != http.StatusForbidden {
		t.Fatalf("checkout without lottery admission returned %d, want 403", resp.StatusCode)
	}
}

func lotteryTestDesign(t *testing.T) string {
	t.Helper()
	original := asyncTestDesign(t, "10", 0)
	raw, err := os.ReadFile(original) //nolint:gosec // the fixture created this file
	if err != nil {
		t.Fatal(err)
	}
	var design struct {
		Boxes []map[string]any    `json:"boxes"`
		Links []map[string]string `json:"links"`
	}
	if err := json.Unmarshal(raw, &design); err != nil {
		t.Fatal(err)
	}
	boxes := design.Boxes[:0]
	for _, box := range design.Boxes {
		switch box["kind"] {
		case "rate_limiter":
			continue
		case "bot_filter":
			box["detect_prob"], box["false_positive_prob"], box["action"] = 1, 0, map[string]any{"kind": "deny"}
		case "lottery":
			box["entry_window_ms"], box["tokens"], box["notify"] = 300, 1, map[string]any{"kind": "constant", "ns": 0}
		}
		boxes = append(boxes, box)
	}
	design.Boxes = boxes
	links := design.Links[:0]
	for _, link := range design.Links {
		if link["from"] == "limiter" {
			continue
		}
		if link["to"] == "limiter" {
			link["to"] = "lottery"
		}
		links = append(links, link)
	}
	design.Links = links
	raw, err = json.Marshal(design)
	if err != nil {
		t.Fatal(err)
	}
	path := filepath.Join(t.TempDir(), "lottery.json")
	if err := os.WriteFile(path, raw, 0o600); err != nil {
		t.Fatal(err)
	}
	return path
}
