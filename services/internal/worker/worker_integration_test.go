//go:build integration

package worker

import (
	"context"
	"encoding/json"
	"fmt"
	"math/rand/v2"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/chinmay29hub/failcraft/services/internal/fakepay"
	"github.com/chinmay29hub/failcraft/services/internal/mq"
	"github.com/chinmay29hub/failcraft/services/internal/testinfra"
	"github.com/chinmay29hub/failcraft/services/internal/testpg"
)

func TestWorkerBrokerAndPayments(t *testing.T) {
	_, dsn := testpg.Start(t, 16)
	amqpURL, _ := testinfra.RabbitMQ(t)
	pay := httptest.NewServer(fakepay.New(fakepay.Config{BoxID: "pay"}).Handler())
	t.Cleanup(pay.Close)
	env := map[string]string{"FAILCRAFT_DSN": dsn, "FAILCRAFT_AMQP": amqpURL, "FAILCRAFT_PAY_URL": pay.URL}

	t.Run("outbox payment commits and a late capture refunds", func(t *testing.T) {
		w := workerFixture(t, env, "payments", true, 0, true, false)
		held := insertHeld(t, w, "held", "pending", "")
		expired := insertHeld(t, w, "expired", "cancelled", "expired")
		for _, id := range []uint64{held, expired} {
			publish(t, w, mq.Message{Type: "order_created", Order: id, SKU: "sku", Qty: 1})
		}
		admin(t, w, "/admin/start", "")
		eventually(t, func() bool {
			var state, paid, refund string
			err := w.db.QueryRow(t.Context(), `SELECT h.status, COALESCE(h.payment_id,''), COALESCE(e.refund_id,'')
FROM orders h, orders e WHERE h.id=$1 AND e.id=$2`, held, expired).Scan(&state, &paid, &refund)
			return err == nil && state == "confirmed" && paid != "" && refund != ""
		})
	})

	t.Run("crash before ack respects the dedupe setting", func(t *testing.T) {
		for _, dedupe := range []bool{true, false} {
			queue := fmt.Sprintf("crash-%t", dedupe)
			w := workerFixture(t, env, queue, false, 0, dedupe, false)
			w.crashStep = func(_ *rand.Rand, d mq.Delivery) int {
				if !d.Redelivered {
					return 4
				}
				return 0
			}
			for id := range 50 {
				publish(t, w, mq.Message{Type: "order_requested", Key: fmt.Sprintf("%s/%d", queue, id), SKU: "sku", Qty: 1})
			}
			admin(t, w, "/admin/start", "")
			m := waitOutcomes(t, w, 50)
			var rows int
			err := w.db.QueryRow(t.Context(), "SELECT count(*) FROM orders WHERE key LIKE $1 AND status='confirmed'", queue+"/%").Scan(&rows)
			want := 100
			if dedupe {
				want = 50
			}
			if err != nil || rows != want {
				t.Fatalf("%s: confirmed rows = %d (%v), want %d", queue, rows, err, want)
			}
			if dedupe && m["duplicate"] != 50 {
				t.Fatalf("%s: duplicate metric missing: %v", queue, m)
			}
		}
	})

	t.Run("reset purges and poison dead-letters after start", func(t *testing.T) {
		w := workerFixture(t, env, "poison", false, 1, true, false)
		msg := mq.Message{Type: "order_requested", Key: "poison-claim", SKU: "sku", Qty: 1}
		publish(t, w, msg)
		eventually(t, func() bool {
			n, err := w.Pending()
			return n == 1 && err == nil
		})
		admin(t, w, "/admin/reset", `{"seed":42,"payment_window_ms":1000}`)
		n, err := w.Pending()
		if err != nil || n != 0 {
			t.Fatalf("reset worker pending = %d (%v)", n, err)
		}
		publish(t, w, msg)
		admin(t, w, "/admin/start", "")
		eventually(t, func() bool {
			n, err := w.admin.Ready(w.cfg.Queue.Name + ".dlq")
			return err == nil && n == 1
		})
		var rows int
		if err := w.db.QueryRow(t.Context(), "SELECT count(*) FROM orders WHERE key=$1", msg.Key).Scan(&rows); err != nil || rows != 0 {
			t.Fatalf("poison orders = %d (%v)", rows, err)
		}
		if n := w.metrics.Drain().Counters[`requests_total{box="worker",outcome="poison"}`]; n != 1 {
			t.Fatalf("poison counter = %d, want 1", n)
		}
	})

	t.Run("declined payment restores Valkey once", func(t *testing.T) {
		addr, password := testinfra.Valkey(t)
		decline := httptest.NewServer(fakepay.New(fakepay.Config{BoxID: "pay", FailProb: 1}).Handler())
		t.Cleanup(decline.Close)
		kvEnv := map[string]string{
			"FAILCRAFT_DSN": dsn, "FAILCRAFT_AMQP": amqpURL, "FAILCRAFT_PAY_URL": decline.URL,
			"FAILCRAFT_VALKEY": addr, "FAILCRAFT_VALKEY_PASSWORD": password,
		}
		w := workerFixture(t, kvEnv, "decline", true, 0, true, true)
		if err := w.kv.Release(t.Context(), "sku", 4); err != nil {
			t.Fatal(err)
		}
		id := insertHeld(t, w, "declined", "pending", "")
		message := mq.Message{Type: "order_created", Order: id, SKU: "sku", Qty: 1}
		publish(t, w, message)
		publish(t, w, message)
		admin(t, w, "/admin/start", "")
		waitOutcomes(t, w, 2)
		if stock, err := w.kv.Get(t.Context(), "sku"); err != nil || stock != 5 {
			t.Fatalf("restored Valkey stock = %d (%v), want 5", stock, err)
		}
	})
}

func waitOutcomes(t *testing.T, w *Worker, want uint64) map[string]uint64 {
	t.Helper()
	counts := make(map[string]uint64)
	eventually(t, func() bool {
		m := w.metrics.Drain().Counters
		var done uint64
		for _, outcome := range []string{"ok", "failed", "duplicate"} {
			counts[outcome] += m[`requests_total{box="worker",outcome="`+outcome+`"}`]
			done += counts[outcome]
		}
		return done >= want
	})
	return counts
}

func workerFixture(t *testing.T, env map[string]string, queue string, payment bool, poison float64, dedupe, kv bool) *Worker {
	t.Helper()
	cfg := Config{
		BoxID: "worker", Worker: json.RawMessage(fmt.Sprintf(`{"concurrency":1,"pool_size":5,
 "process_time":{"kind":"constant","ns":0},"db_timeout_ms":1000,
 "idempotent":%t,"poison_prob":%g,"restart_ms":1}`, dedupe, poison)),
		Orders: StoreLink{BoxID: "pg", Strategy: "conditional_update"},
		Queue: QueueLink{BoxID: "broker", Name: queue, Broker: json.RawMessage(
			`{"kind":"rabbitmq","prefetch":1,"delivery_limit":2,"memory_alarm_msgs":1000,"dead_letter":true}`)},
	}
	if payment {
		cfg.Payment = &PaymentLink{BoxID: "pay", TimeoutMS: 1000}
	}
	if kv {
		cfg.Stock = &StockLink{BoxID: "kv", Kind: "cache_kv", Strategy: "lua_reservation"}
	}
	w, err := New(t.Context(), cfg, func(name string) string { return env[name] })
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(w.Close)
	return w
}

func insertHeld(t *testing.T, w *Worker, key, status, reason string) uint64 {
	t.Helper()
	var id uint64
	err := w.db.QueryRow(t.Context(), `INSERT INTO orders(req,attempt,buyer,sku,qty,key,status,cancel_reason)
VALUES(1,1,1,'sku',1,$1,$2,NULLIF($3,'')) RETURNING id`, key, status, reason).Scan(&id)
	if err != nil {
		t.Fatal(err)
	}
	return id
}

func publish(t *testing.T, w *Worker, message mq.Message) {
	t.Helper()
	if err := w.admin.Publish(t.Context(), w.cfg.Queue.Name, message); err != nil {
		t.Fatal(err)
	}
}

func admin(t *testing.T, w *Worker, path, body string) {
	t.Helper()
	out := httptest.NewRecorder()
	w.Handler().ServeHTTP(out, httptest.NewRequestWithContext(t.Context(), http.MethodPost, path, strings.NewReader(body)))
	if out.Code != http.StatusNoContent {
		t.Fatalf("%s = %d %s", path, out.Code, out.Body)
	}
}

func eventually(t *testing.T, done func() bool) {
	t.Helper()
	ctx, cancel := context.WithTimeout(t.Context(), 15*time.Second)
	defer cancel()
	ticker := time.NewTicker(20 * time.Millisecond)
	defer ticker.Stop()
	for !done() {
		select {
		case <-ticker.C:
		case <-ctx.Done():
			t.Fatal("worker condition did not settle")
		}
	}
}
