//go:build e2e

package e2e

import (
	"os"
	"testing"
)

// heavy skips a test unless FAILCRAFT_E2E_HEAVY=1: these stacks need 1-3 GiB of RAM and, for the first run,
// multi-GB image pulls, so the nightly catalogue-real job opts in and `make e2e-real` does not.
func heavy(t *testing.T) {
	t.Helper()
	if os.Getenv("FAILCRAFT_E2E_HEAVY") != "1" {
		t.Skip("heavy stack: set FAILCRAFT_E2E_HEAVY=1")
	}
}

// upHeavy is up with the opt-ins the source-available (CockroachDB) and amd64-only (Vitess, emulated on arm64) stores need.
func upHeavy(t *testing.T, designJSON []byte) {
	t.Helper()
	fc(t, "up", "flashsale", "--design", writeTemp(t, "design.json", designJSON), "--yes", "--no-ui",
		"--opt-in", "cockroachdb,vitess", "--emulate-amd64")
}

// dsqlSwap is preset 4 with its database replaced by a one-node distributed SQL box of this flavor.
func dsqlSwap(t *testing.T, flavor map[string]any, isolation, strategy string) []byte {
	return patch(t, preset(t, 4), map[string]any{"/boxes/3": map[string]any{
		"id": "pg", "kind": "distributed_sql", "flavor": flavor, "isolation": isolation, "strategy": map[string]any{"kind": strategy},
		"max_connections": 100, "nodes": 1, "cores_per_node": 2,
		"stmt_time":   map[string]any{"kind": "exponential", "mean_ns": 500000},
		"commit_time": map[string]any{"kind": "exponential", "mean_ns": 1000000},
		"raft_rtt":    map[string]any{"kind": "exponential", "mean_ns": 2000000},
	}})
}

// assertSwapRun runs the default scenario on the stack that is up: orders confirm and nothing oversells.
func assertSwapRun(t *testing.T) {
	t.Helper()
	rf, ledger := runReal(t, defaultScenario(t), seed2a)
	if goodput(ledger) == 0 {
		t.Fatal("no order confirmed")
	}
	assertCheckStatus(t, rf, "oversold", "pass")
	assertCheckStatus(t, rf, "duplicate_orders", "pass")
}

func TestTiDBPreset4Swap(t *testing.T) {
	heavy(t)
	upHeavy(t, dsqlSwap(t, map[string]any{"kind": "tidb", "tso_time": map[string]any{"kind": "exponential", "mean_ns": 500000}}, "repeatable_read", "conditional_update"))
	assertSwapRun(t)
}

func TestVitessPreset4Swap(t *testing.T) {
	heavy(t)
	upHeavy(t, dsqlSwap(t, map[string]any{"kind": "vitess"}, "read_committed", "conditional_update"))
	assertSwapRun(t)
}

func TestYugabytePreset4Swap(t *testing.T) {
	heavy(t)
	upHeavy(t, dsqlSwap(t, map[string]any{"kind": "yugabyte", "read_committed_enabled": true}, "read_committed", "conditional_update"))
	assertSwapRun(t)
}

func TestCockroachPreset4Swap(t *testing.T) {
	heavy(t)
	upHeavy(t, dsqlSwap(t, map[string]any{"kind": "cockroachdb"}, "serializable", "conditional_update"))
	assertSwapRun(t)
}

// TestCockroachRetries40001: the read-then-write strategy under SERIALIZABLE conflicts on the hot row, so CockroachDB
// answers 40001 and the checkout retries; the stock still never oversells.
func TestCockroachRetries40001(t *testing.T) {
	heavy(t)
	upHeavy(t, dsqlSwap(t, map[string]any{"kind": "cockroachdb"}, "serializable", "naive_rmw"))
	rf, _ := runReal(t, defaultScenario(t), seed2a)
	if n := sumCounter(rf, checkoutErrors); n == 0 {
		t.Errorf("%s = 0, want serialization failures from CockroachDB", checkoutErrors)
	}
	if n := sumCounter(rf, checkoutRetries); n == 0 {
		t.Errorf("%s = 0, want the checkout to retry them", checkoutRetries)
	}
	assertCheckStatus(t, rf, "oversold", "pass")
}
