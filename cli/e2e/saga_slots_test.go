//go:build e2e

package e2e

import "testing"

// TestSagaSlotsBacklog runs the order saga on a real Temporal dev server with one activity slot and then many: the
// worker must publish activity_slots_busy and task_queue_backlog, and the backlog must grow when slots are scarce
// (the model's direction).
func TestSagaSlotsBacklog(t *testing.T) {
	var base []byte
	for _, c := range loadConformanceFile(t, "conformance/flashsale-catalogue.json") {
		if c.Name == "p04-order-saga-retries-and-cancels" {
			base = c.Design
		}
	}
	if base == nil {
		t.Fatal("catalogue case p04-order-saga-retries-and-cancels not found")
	}
	// 40 buyers in 500 ms: more than 1 slot can serve at once, few enough that the queue drains before the timeout.
	scenario := patch(t, defaultScenario(t), map[string]any{"/buyers/count": 40, "/buyers/arrival/window_ms": 500, "/buyers/double_click_prob": 0})
	var busy, backlog [2]float64
	for i, slots := range []int{1, 64} {
		up(t, patch(t, base, map[string]any{"/boxes/5/slots": slots}))
		rf, _ := runReal(t, scenario, seed2a)
		var ok bool
		if busy[i], ok = maxGauge(rf, `activity_slots_busy{box="saga"}`); !ok {
			t.Fatalf("slots=%d: activity_slots_busy was not published", slots)
		}
		if backlog[i], ok = maxGauge(rf, `task_queue_backlog{box="saga"}`); !ok {
			t.Fatalf("slots=%d: task_queue_backlog was not published", slots)
		}
		t.Logf("slots=%d: peak busy %g, peak backlog %g", slots, busy[i], backlog[i])
	}
	if busy[0] < 1 || backlog[0] < 1 {
		t.Errorf("slots=1: peak busy %g, backlog %g, want both at least 1 under load", busy[0], backlog[0])
	}
	if backlog[0] <= backlog[1] {
		t.Errorf("peak backlog with 1 slot = %g, with 64 = %g, want it to grow when slots are scarce", backlog[0], backlog[1])
	}
}
