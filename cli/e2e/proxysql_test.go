//go:build e2e

package e2e

import (
	"encoding/json"
	"testing"
)

// mysqlPoolerDesign is preset 4 on MySQL behind a ProxySQL in transaction mode (multiplexing on). pool_size
// leaves room for every checkout connection to hold its own backend, so pinning is not starved.
func mysqlPoolerDesign(t *testing.T, pinProb float64) []byte {
	t.Helper()
	var defaults map[string]map[string]any
	if err := json.Unmarshal(readTestdata(t, "flashsale/box-defaults.json"), &defaults); err != nil {
		t.Fatal(err)
	}
	var d struct {
		Boxes []map[string]any `json:"boxes"`
		Links []map[string]any `json:"links"`
	}
	if err := json.Unmarshal(preset(t, 4), &d); err != nil {
		t.Fatal(err)
	}
	for i, b := range d.Boxes {
		if b["kind"] == "postgres" {
			m := map[string]any{"id": b["id"], "kind": "mysql"}
			for k, v := range defaults["mysql"] {
				m[k] = v
			}
			m["strategy"] = map[string]any{"kind": "conditional_update"}
			d.Boxes[i] = m
		}
	}
	d.Boxes = append(d.Boxes, map[string]any{"id": "pool", "kind": "connection_pooler", "flavor": "proxysql", "mode": "transaction",
		"pool_size": 40, "max_client_conn": 200, "pin_prob": pinProb})
	for _, l := range d.Links {
		if l["from"] == "checkout" && l["role"] == "stock_store" {
			l["to"] = "pool"
		}
	}
	d.Links = append(d.Links, map[string]any{"from": "pool", "to": "pg", "role": "upstream"})
	out, err := json.Marshal(d)
	if err != nil {
		t.Fatal(err)
	}
	return out
}

// TestProxySQLPinningDefeatsMultiplexing runs a real MySQL 9.7 (caching_sha2_password) behind a real ProxySQL: the
// run only completes when ProxySQL authenticated to the backend, and SET @failcraft_pin=1 on every connection
// (pin_prob 1) makes ProxySQL hold one backend connection per client where multiplexing shares few.
func TestProxySQLPinningDefeatsMultiplexing(t *testing.T) {
	const backends = `backend_connections{box="pool"}`
	scenario := patch(t, defaultScenario(t), map[string]any{"/buyers/count": 300, "/skus/0/stock": 300,
		"/buyers/arrival": map[string]any{"kind": "uniform", "window_ms": 6000}})
	peak, mean := map[float64]float64{}, map[float64]float64{}
	for _, pin := range []float64{0, 1} {
		up(t, mysqlPoolerDesign(t, pin))
		rf, ledger := runReal(t, scenario, seed2a)
		if goodput(ledger) == 0 {
			t.Fatalf("pin_prob %g: no order confirmed through ProxySQL", pin)
		}
		assertCheckStatus(t, rf, "oversold", "pass")
		v, ok := maxGauge(rf, backends)
		if !ok {
			t.Fatalf("pin_prob %g: the run has no %s gauge", pin, backends)
		}
		peak[pin], mean[pin] = v, meanActiveGauge(rf, backends)
		t.Logf("pin_prob %g: peak %s = %g, mean while busy %.1f", pin, backends, v, mean[pin])
		down(t)
	}
	// The peak is one sample and moves with host load; the sustained level shows what pinning does.
	if peak[1] < 8 || mean[1] < 1.5*mean[0] {
		t.Errorf("backend connections: pin_prob 0 peak %g mean %.1f, pin_prob 1 peak %g mean %.1f, want pinning to hold many more", peak[0], mean[0], peak[1], mean[1])
	}
}
