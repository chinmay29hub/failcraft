//go:build integration

package outbox

import (
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"net/http/httptest"
	"reflect"
	"strings"
	"testing"
	"time"

	"github.com/chinmay29hub/failcraft/services/internal/mq"
	"github.com/chinmay29hub/failcraft/services/internal/testinfra"
	"github.com/chinmay29hub/failcraft/services/internal/testpg"
)

func TestPollingRelay(t *testing.T) {
	_, dsn := testpg.Start(t, 12)
	amqpURL, _ := testinfra.RabbitMQ(t)
	env := func(name string) string {
		return map[string]string{"FAILCRAFT_DSN": dsn, "FAILCRAFT_AMQP": amqpURL}[name]
	}

	t.Run("publishes batches in ID order", func(t *testing.T) {
		r := relayFixture(t, env, "ordered", 0)
		for order := uint64(1); order <= 25; order++ {
			addOrder(t, r, order)
		}
		admin(t, r.Handler(), "/admin/start", "")
		waitPending(t, r, 0)
		want := make([]uint64, 25)
		for i := range want {
			want[i] = uint64(i + 1)
		}
		wantOrders(t, amqpURL, r.queue, want)
		counts := r.metrics.Drain().Counters
		if counts[r.published] != 25 || counts[`published_total{box="broker"}`] != 25 {
			t.Fatalf("publisher and queue counts = %v, want 25 each", counts)
		}
	})

	t.Run("republishes after a crash", func(t *testing.T) {
		r := relayFixture(t, env, "crash", 0.5)
		for order := uint64(1); order <= 10; order++ {
			addOrder(t, r, order)
		}
		draws := 0
		r.draw = func() float64 {
			draws++
			if draws == 1 {
				return 0
			}
			return 1
		}
		admin(t, r.Handler(), "/admin/start", "")
		waitPending(t, r, 0)
		wantOrders(t, amqpURL, r.queue, []uint64{1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10})
		if published := r.metrics.Drain().Counters[r.published]; published != 20 {
			t.Fatalf("published = %d, want 20", published)
		}
	})

	t.Run("reset pauses until restart", func(t *testing.T) {
		r := relayFixture(t, env, "reset", 0)
		h := r.Handler()
		addOrder(t, r, 1)
		admin(t, h, "/admin/start", "")
		waitPending(t, r, 0)
		admin(t, h, "/admin/reset", `{"seed":19,"payment_window_ms":1000}`)
		addOrder(t, r, 2)
		timer := time.NewTimer(3 * r.interval)
		defer timer.Stop()
		select {
		case <-timer.C:
		case <-t.Context().Done():
			t.Fatal(t.Context().Err())
		}
		out := httptest.NewRecorder()
		h.ServeHTTP(out, httptest.NewRequestWithContext(t.Context(), http.MethodGet, "/admin/state", nil))
		if out.Code != http.StatusOK || strings.TrimSpace(out.Body.String()) != `{"pending":1}` {
			t.Fatalf("paused state = %d %s", out.Code, out.Body)
		}
		admin(t, h, "/admin/start", "")
		waitPending(t, r, 0)
		wantOrders(t, amqpURL, r.queue, []uint64{2})
	})
}

func relayFixture(t *testing.T, env func(string) string, queue string, crashProb float64) *Relay {
	t.Helper()
	policy := pollingConfig{CrashProb: crashProb, RestartMS: 100}
	policy.Mode.Kind, policy.Mode.IntervalMS, policy.Mode.Batch = "polling", 50, 10
	raw, err := json.Marshal(policy)
	if err != nil {
		t.Fatal(err)
	}
	r, err := New(t.Context(), Config{
		BoxID: "relay", Relay: raw, Source: StoreLink{BoxID: "orders"},
		Queue: QueueLink{BoxID: "broker", Name: queue, Broker: json.RawMessage(
			`{"kind":"rabbitmq","prefetch":4,"delivery_limit":4,"memory_alarm_msgs":1000,"dead_letter":true}`)},
	}, env)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(r.Close)
	return r
}

func addOrder(t *testing.T, r *Relay, order uint64) {
	t.Helper()
	payload, err := json.Marshal(mq.Message{Type: "order_created", Order: order, SKU: "sku", Qty: 1})
	if err != nil {
		t.Fatal(err)
	}
	if _, err := r.pool.Exec(t.Context(), "INSERT INTO outbox (order_id, payload) VALUES ($1, $2)", order, payload); err != nil {
		t.Fatal(err)
	}
}

func admin(t *testing.T, h http.Handler, path, body string) {
	t.Helper()
	w := httptest.NewRecorder()
	h.ServeHTTP(w, httptest.NewRequestWithContext(t.Context(), http.MethodPost, path, strings.NewReader(body)))
	if w.Code != http.StatusNoContent {
		t.Fatalf("%s = %d %s", path, w.Code, w.Body)
	}
}

func waitPending(t *testing.T, r *Relay, expected int64) {
	t.Helper()
	ctx, cancel := context.WithTimeout(t.Context(), 10*time.Second)
	defer cancel()
	ticker := time.NewTicker(10 * time.Millisecond)
	defer ticker.Stop()
	for {
		n, err := r.Pending(ctx)
		if err != nil {
			t.Fatal(err)
		}
		if n == expected {
			return
		}
		select {
		case <-ticker.C:
		case <-ctx.Done():
			t.Fatalf("%d pending, want %d", n, expected)
		}
	}
}

func wantOrders(t *testing.T, addr, queue string, expected []uint64) {
	t.Helper()
	client, err := mq.Dial(addr)
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = client.Close() }()
	ctx, cancel := context.WithTimeout(t.Context(), 10*time.Second)
	defer cancel()
	got := make([]uint64, 0, len(expected))
	err = client.Consume(ctx, queue, 1, func(_ context.Context, d mq.Delivery) mq.Ack {
		got = append(got, d.Order)
		if len(got) == len(expected) {
			cancel()
		}
		return mq.AckOK
	})
	if err != nil && !errors.Is(err, context.Canceled) {
		t.Fatal(err)
	}
	if !reflect.DeepEqual(got, expected) {
		t.Fatalf("received orders = %v, want %v", got, expected)
	}
}

func TestBatchFailureKeepsOutboxUnsent(t *testing.T) {
	_, dsn := testpg.Start(t, 10)
	amqpURL, _ := testinfra.RabbitMQ(t)
	r := relayFixture(t, func(key string) string {
		return map[string]string{"FAILCRAFT_DSN": dsn, "FAILCRAFT_AMQP": amqpURL}[key]
	}, "reject", 0)
	addOrder(t, r, 1)
	if _, err := r.pool.Exec(t.Context(), "INSERT INTO outbox (order_id, payload) VALUES (2, '42')"); err != nil {
		t.Fatal(err)
	}
	if err := r.tick(t.Context()); err == nil {
		t.Fatal("malformed message did not abort the transaction")
	}
	waitPending(t, r, 2)
	if _, err := r.pool.Exec(t.Context(), "DELETE FROM outbox WHERE order_id = 2 AND sent_at IS NULL"); err != nil {
		t.Fatal(err)
	}
	if err := r.tick(t.Context()); err != nil {
		t.Fatal(err)
	}
	waitPending(t, r, 0)
	wantOrders(t, amqpURL, r.queue, []uint64{1, 1})
}
