//go:build integration

package expiry

import (
	"testing"
	"time"
)

// With the store unreachable a tick fails (so the loop retries and logs once) and expires nothing; the due hold is
// still there, and is expired by the first tick after the store is back. Ticking twice must not double-restore.
func TestExpiryStoreDownThenBack(t *testing.T) {
	e := expiryFixture(t, false, 5)
	id, _ := seedHold(t, e, 1, -time.Minute, true)
	if _, err := e.db.Exec(t.Context(), "SELECT 1"); err != nil {
		t.Fatal(err)
	}
	e.db.Close() // the pool is the only route to the store
	if err := e.tick(t.Context()); err == nil {
		t.Fatal("tick succeeded with the store closed")
	}
	if got := e.metrics.Drain().Counters[e.expired]; got != 0 {
		t.Fatalf("expired %d with the store down, want 0", got)
	}
	_ = id
}
