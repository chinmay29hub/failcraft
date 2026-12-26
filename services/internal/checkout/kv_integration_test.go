//go:build integration

package checkout

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"net/http/httptest"
	"sync/atomic"
	"testing"
	"time"

	"github.com/chinmay29hub/failcraft/services/internal/fakepay"
	"github.com/chinmay29hub/failcraft/services/internal/mq"
	"github.com/chinmay29hub/failcraft/services/internal/svc"
	"github.com/chinmay29hub/failcraft/services/internal/testinfra"
	"github.com/chinmay29hub/failcraft/services/internal/testpg"
	"github.com/chinmay29hub/failcraft/services/internal/vstock"
)

func kvConfig() Config {
	cfg := testConfig()
	cfg.Store = StoreLink{BoxID: "kv", Kind: "cache_kv", Strategy: json.RawMessage(`{"kind":"lua_reservation"}`)}
	return cfg
}

func queueLink(limit uint32) *QueueLink {
	return &QueueLink{BoxID: "orders", Name: "orders", Broker: json.RawMessage(fmt.Sprintf(
		`{"kind":"rabbitmq","prefetch":4,"delivery_limit":20,"memory_alarm_msgs":%d}`, limit))}
}

func startKV(t *testing.T, cfg Config, qty int64, pay *fakepay.Config, queueURL string) (*Server, srv) {
	t.Helper()
	superDSN, appDSN := testpg.Start(t, 40)
	v := srv{env: env{super: newPool(t, superDSN, 2)}}
	v.seed(t, sku, qty, nil)
	if pay != nil {
		ps := httptest.NewServer(fakepay.New(*pay).Handler())
		t.Cleanup(ps.Close)
		cfg.Payment = &PaymentLink{BoxID: "pay", URL: ps.URL, TimeoutMS: 1000}
		v.payURL = ps.URL
	}
	addr, password := testinfra.Valkey(t)
	s, err := NewServerWithEndpoints(t.Context(), cfg, appDSN, StockEndpoints{ValkeyAddr: addr, ValkeyPassword: password, AMQPURL: queueURL})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(s.Close)
	v.app = s.pool
	v.warm(t)
	seedKV(t, s, qty)
	httpServer := httptest.NewServer(s.Handler())
	t.Cleanup(httpServer.Close)
	v.url = httpServer.URL
	return s, v
}

func seedKV(t *testing.T, s *Server, qty int64) {
	t.Helper()
	if changed, err := s.valkey.(*vstock.Client).CompareAndSet(t.Context(), sku, 0, qty); err != nil || !changed {
		t.Fatalf("seed Valkey: changed %v, error %v", changed, err)
	}
}

func kvValue(t *testing.T, s *Server) int64 {
	t.Helper()
	value, err := s.valkey.Get(t.Context(), sku)
	if err != nil {
		t.Fatal(err)
	}
	return value
}

func TestKVSyncPathConfirms(t *testing.T) {
	s, v := startKV(t, kvConfig(), 5, payCfg(1, 0), "")
	got := tally(t, v.buyAll(t, 20))
	allow(t, got, "ok", "sold_out")
	if got["ok"] != 5 || got["sold_out"] != 15 || kvValue(t, s) != 0 || v.orders(t, "status = 'confirmed'") != 5 {
		t.Fatalf("outcomes %v, Valkey %d, confirmed %d", got, kvValue(t, s), v.orders(t, "status = 'confirmed'"))
	}
	metrics := v.drain(t)
	reserved := svc.MetricID("requests_total", "box", "kv", "outcome", "reserved")
	soldOut := svc.MetricID("requests_total", "box", "kv", "outcome", "sold_out")
	depth := svc.MetricID("queue_depth", "box", "kv")
	if metrics.Counters[reserved] != 5 || metrics.Counters[soldOut] != 15 || metrics.Gauges[depth] != 0 {
		t.Fatalf("Valkey counters or gauge differ: %+v", metrics)
	}
	if v.stock(t) != 5 {
		t.Fatalf("SQL stock row changed to %d; want its original value 5", v.stock(t))
	}
}

func TestKVOrderStoreFailureReleases(t *testing.T) {
	addr, password := testinfra.Valkey(t)
	cfg := kvConfig()
	s, err := NewServerWithEndpoints(t.Context(), cfg, "postgres://ignored@127.0.0.1:1/unused", StockEndpoints{ValkeyAddr: addr, ValkeyPassword: password})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(s.Close)
	seedKV(t, s, 2)
	server := httptest.NewServer(s.Handler())
	t.Cleanup(server.Close)
	v := srv{url: server.URL}
	if code, r, _ := v.buy(t, "no-orders", 1); code != http.StatusServiceUnavailable || r.Outcome != "error" || kvValue(t, s) != 2 {
		t.Fatalf("response %d %+v, Valkey %d; want error and restored stock", code, r, kvValue(t, s))
	}
}

func TestKVOutboxPathWritesOutboxRow(t *testing.T) {
	cfg := kvConfig()
	cfg.Orders = &OrderLink{BoxID: "pg", Outbox: true}
	s, v := startKV(t, cfg, 5, payCfg(1, 0), "")
	// The first outbox insert fails after the order write. A sequence survives that rollback.
	v.exec(t, `CREATE SEQUENCE first_outbox_attempt;
		GRANT USAGE ON SEQUENCE first_outbox_attempt TO failcraft_app;
		CREATE FUNCTION retry_outbox_once() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN
		IF nextval('first_outbox_attempt') = 1 THEN RAISE EXCEPTION 'retry once' USING ERRCODE = '40001'; END IF;
		RETURN NEW; END; $$;
		CREATE TRIGGER retry_outbox BEFORE INSERT ON outbox FOR EACH ROW EXECUTE FUNCTION retry_outbox_once()`)
	code, r, raw := v.buy(t, "outbox-key", 9)
	if code != http.StatusOK || r.Outcome != "ok" || r.OrderID == 0 || kvValue(t, s) != 4 {
		t.Fatalf("response %d %s, Valkey %d; want one held outbox order", code, raw, kvValue(t, s))
	}
	if v.live(t) != 1 || v.state(t, r.OrderID).status != "pending" || v.num(t, "SELECT count(*) FROM outbox") != 1 {
		t.Fatal("the retried transaction must leave one pending order and one outbox row")
	}
	var payload []byte
	if err := v.app.QueryRow(t.Context(), "SELECT payload FROM outbox WHERE order_id = $1", r.OrderID).Scan(&payload); err != nil {
		t.Fatal(err)
	}
	var msg mq.Message
	if err := json.Unmarshal(payload, &msg); err != nil || msg.Type != "order_created" || msg.Order != r.OrderID ||
		msg.Key != "outbox-key" || msg.Buyer != 9 || msg.SKU != sku || msg.Qty != 1 || msg.Req == 0 || msg.Attempt != 1 {
		t.Fatalf("outbox payload = %+v, %v", msg, err)
	}
	var snapshot struct{ Payments []json.RawMessage }
	getJSON(t, http.MethodGet, v.payURL+"/admin/snapshot", &snapshot)
	if len(snapshot.Payments) != 0 || v.drain(t).Counters[svc.MetricID("retries_total", "box", "checkout")] != 1 {
		t.Fatal("outbox checkout must retry SQL once and leave payment to the worker")
	}
	// Exhausting the policy after definite rollbacks releases the one held claim.
	v.exec(t, `CREATE OR REPLACE FUNCTION retry_outbox_once() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN
		RAISE EXCEPTION 'always retry' USING ERRCODE = '40001'; END; $$;`)
	code, r, raw = v.buy(t, "outbox-rollbacks", 10)
	if code != http.StatusServiceUnavailable || r.Code != "40001" || kvValue(t, s) != 4 ||
		v.live(t) != 1 || v.num(t, "SELECT count(*) FROM outbox") != 1 {
		t.Fatalf("exhausted retries got %d %s and Valkey %d; want error with the claim restored", code, raw, kvValue(t, s))
	}
	metrics := v.drain(t)
	if metrics.Counters[svc.MetricID("retries_total", "box", "checkout")] != 2 ||
		metrics.Counters[svc.MetricID("requests_total", "box", "kv", "outcome", "reserved")] != 1 {
		t.Fatalf("exhausted retries recorded unexpected counters: %v", metrics.Counters)
	}
}

func TestKVDirectPathPublishes(t *testing.T) {
	queueURL, _ := testinfra.RabbitMQ(t)
	cfg := kvConfig()
	cfg.Queue = queueLink(20)
	s, v := startKV(t, cfg, 2, payCfg(1, 0), queueURL)
	code, r, _ := v.buy(t, "direct-key", 9)
	if code != http.StatusOK || r != (reply{Outcome: "ok"}) || v.live(t) != 0 || kvValue(t, s) != 1 {
		t.Fatalf("response %d %+v, orders %d, Valkey %d; want queued without SQL order", code, r, v.live(t), kvValue(t, s))
	}
	ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
	defer cancel()
	got := make(chan mq.Message, 1)
	var pending atomic.Int64
	err := s.broker.ConsumeTracked(ctx, cfg.Queue.Name, &pending, func(_ context.Context, d mq.Delivery) mq.Ack {
		got <- d.Message
		cancel()
		return mq.AckOK
	})
	if err != nil || len(got) != 1 {
		t.Fatalf("consume: %v, got %d messages", err, len(got))
	}
	msg := <-got
	if msg.Type != "order_requested" || msg.Order != 0 || msg.Key != "direct-key" || msg.Buyer != 9 ||
		msg.SKU != sku || msg.Qty != 1 || msg.Req == 0 || msg.Attempt != 1 {
		t.Fatalf("direct payload = %+v", msg)
	}
}

func TestKVDirectPublishRejectedReleases(t *testing.T) {
	queueURL, _ := testinfra.RabbitMQ(t)
	cfg := kvConfig()
	cfg.Queue = queueLink(0)
	s, v := startKV(t, cfg, 2, nil, queueURL)
	ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
	defer cancel()
	rejected := false
	for accepted := range 20 {
		err := s.broker.Publish(ctx, cfg.Queue.Name, mq.Message{Type: "order_requested", Key: "prefill", SKU: sku, Qty: 1})
		if errors.Is(err, mq.ErrRejected) {
			t.Logf("broker accepted %d messages before applying max length 0", accepted)
			rejected = true
			break
		}
		if err != nil {
			t.Fatal(err)
		}
		_ = sleep(ctx, 20*time.Millisecond)
	}
	if !rejected {
		t.Fatal("broker did not issue an explicit NACK")
	}
	code, r, _ := v.buy(t, "rejected-key", 1)
	if code != http.StatusServiceUnavailable || r.Code != codeQueueRejected || kvValue(t, s) != 2 || v.live(t) != 0 {
		t.Fatalf("response %d %+v, Valkey %d, live %d; want explicit rejection and restored stock", code, r, kvValue(t, s), v.live(t))
	}
}

func TestKVUnconfirmedPublishKeepsTheClaimForReplay(t *testing.T) {
	cfg := kvConfig()
	cfg.Checkout.Idempotency = true
	s, v := startKV(t, cfg, 2, nil, "")
	k := s.store.(*KV)
	k.queue = queueLink(20)
	var publishes atomic.Uint32
	k.deps.Publish = func(context.Context, string, mq.Message) error {
		publishes.Add(1)
		return context.DeadlineExceeded
	}
	server := httptest.NewServer(s.Handler())
	t.Cleanup(server.Close)
	v.url = server.URL
	for range 2 {
		code, r, _ := v.buy(t, "same-claim", 1)
		if code != http.StatusServiceUnavailable || r.Code != codeQueueUnconfirmed || kvValue(t, s) != 1 {
			t.Fatalf("response %d %+v, Valkey %d; want unconfirmed with the same hold", code, r, kvValue(t, s))
		}
	}
	if publishes.Load() != 1 {
		t.Fatalf("published %d times after unconfirmed response, want one", publishes.Load())
	}
}

func TestKVCancelRestoresAfterCommit(t *testing.T) {
	s, v := startKV(t, kvConfig(), 2, payCfg(1, 0), "")
	r := s.store.Reserve(t.Context(), attemptBy(1))
	if r.Outcome != "ok" || v.state(t, r.Order).status != "pending" || kvValue(t, s) != 1 {
		t.Fatalf("reservation %+v, Valkey %d; want one pending hold", r, kvValue(t, s))
	}
	if err := s.store.Cancel(t.Context(), r.Order, "payment_failed"); err != nil {
		t.Fatal(err)
	}
	// Simulate losing the write that acknowledged a release after Valkey applied it.
	v.exec(t, "UPDATE orders SET stock_restored_at = NULL WHERE id = $1", r.Order)
	if err := s.store.Cancel(t.Context(), r.Order, "payment_failed"); err != nil {
		t.Fatal(err)
	}
	if kvValue(t, s) != 2 || v.orders(t, "status = 'cancelled' AND cancel_reason = 'payment_failed' AND stock_restored_at IS NOT NULL") != 1 {
		t.Fatalf("retry left Valkey %d or failed to persist the repair marker", kvValue(t, s))
	}
}
