//go:build integration

package outbox

import (
	"testing"

	"github.com/chinmay29hub/failcraft/services/internal/testinfra"
	"github.com/chinmay29hub/failcraft/services/internal/testpg"
)

// With the broker unreachable the relay publishes nothing, fails every tick, and keeps every row pending, so
// nothing is lost and a broker that comes back receives each row once.
func TestRelayBrokerUnavailableKeepsRows(t *testing.T) {
	_, dsn := testpg.Start(t, 10)
	amqpURL, _ := testinfra.RabbitMQ(t)
	r := relayFixture(t, func(key string) string {
		return map[string]string{"FAILCRAFT_DSN": dsn, "FAILCRAFT_AMQP": amqpURL}[key]
	}, "nobroker", 0)
	// the broker "dies": the relay's connection drops and its address no longer answers
	r.disconnect()
	r.amqpURL = "amqp://guest:guest@127.0.0.1:1/"
	for order := uint64(1); order <= 3; order++ {
		addOrder(t, r, order)
	}
	for range 3 {
		if err := r.tick(t.Context()); err == nil {
			t.Fatal("tick succeeded without a broker")
		}
	}
	waitPending(t, r, 3)
	r.amqpURL = amqpURL // the broker is back: the next tick delivers all of it
	if err := r.tick(t.Context()); err != nil {
		t.Fatal(err)
	}
	waitPending(t, r, 0)
	if got := r.metrics.Drain().Counters[r.published]; got != 3 {
		t.Fatalf("published %d, want exactly the 3 rows, once each", got)
	}
}
