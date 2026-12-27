//go:build integration

package reconciler

import (
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"strconv"
	"sync/atomic"
	"testing"
	"time"

	"github.com/chinmay29hub/failcraft/services/internal/svc"
	"github.com/chinmay29hub/failcraft/services/internal/testinfra"
	"github.com/chinmay29hub/failcraft/services/internal/testpg"
)

func TestRepairsKVDriftUsingClaimedQuantity(t *testing.T) {
	cfg := Config{
		BoxID: "repair", Reconciler: json.RawMessage(`{"interval_ms":50,"repair_stock":true}`),
		Orders: StoreLink{BoxID: "pg"}, Stock: &StockLink{BoxID: "kv", Kind: "cache_kv", Strategy: "lua_reservation"},
	}
	r := testReconciler(t, cfg, "")
	execSQL(t, r, "INSERT INTO skus(id,stock,stock_initial) VALUES ('sku',10,10)")
	insertOrder(t, r, "pending", 3, time.Minute)
	insertOrder(t, r, "confirmed", 2, time.Minute)
	if err := r.kv.Release(t.Context(), "sku", 9); err != nil {
		t.Fatal(err)
	}
	for range 2 {
		if err := r.tick(t.Context()); err != nil {
			t.Fatal(err)
		}
	}
	if state, err := r.kv.Get(t.Context(), "sku"); err != nil || state != 5 {
		t.Fatalf("stock = %d (%v), want 5", state, err)
	}
	if n := r.metrics.Drain().Counters[r.counter("stock")]; n != 1 {
		t.Fatalf("stock repairs = %d, want 1", n)
	}
}

func TestRepairsPaymentsAndLeavesInFlightAndYoungOrders(t *testing.T) {
	var refunds atomic.Uint32
	provider := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, req *http.Request) {
		if req.URL.Path == "/v1/payments/pay_4/refund" && req.Method == http.MethodPost {
			refunds.Add(1)
			svc.WriteJSON(w, http.StatusOK, payment{ID: "pay_4", Status: "refunded"})
			return
		}
		if req.URL.Path != "/v1/payments" || req.URL.Query().Get("include_in_flight") != "true" {
			t.Errorf("unexpected provider request: %s %s", req.Method, req.URL.RequestURI())
			w.WriteHeader(http.StatusBadRequest)
			return
		}
		order := req.URL.Query().Get("order")
		status := map[string]string{"1": "captured", "2": "declined", "4": "captured", "6": "in_flight"}[order]
		data := []payment{}
		if status != "" {
			data = append(data, payment{ID: "pay_" + order, Status: status})
		}
		svc.WriteJSON(w, http.StatusOK, map[string][]payment{"data": data})
	}))
	t.Cleanup(provider.Close)
	cfg := Config{
		BoxID: "repair", Reconciler: json.RawMessage(`{"interval_ms":50,"repair_payments":true,"settle_after_ms":1000}`),
		Orders: StoreLink{BoxID: "pg", Strategy: "conditional_update"}, Payment: &PaymentLink{BoxID: "pay"},
	}
	r := testReconciler(t, cfg, provider.URL)
	execSQL(t, r, "INSERT INTO skus(id,stock,stock_initial) VALUES ('sku',5,10)")
	for _, status := range []string{"pending", "pending", "pending", "cancelled"} {
		insertOrder(t, r, status, 1, time.Minute)
	}
	insertOrder(t, r, "pending", 1, -time.Hour)
	insertOrder(t, r, "pending", 1, time.Minute)
	for range 2 {
		if err := r.tick(t.Context()); err != nil {
			t.Fatal(err)
		}
	}
	want := []string{"confirmed", "cancelled", "cancelled", "cancelled", "pending", "pending"}
	for i, expected := range want {
		var status, refund string
		err := r.db.QueryRow(t.Context(), "SELECT status, COALESCE(refund_id,'') FROM orders WHERE id=$1", i+1).Scan(&status, &refund)
		if err != nil || expected != status || (i == 3 && refund != "pay_4") {
			t.Fatalf("order %d = (%s, %s, %v), want %s", i+1, status, refund, err, expected)
		}
	}
	var stock int64
	if err := r.db.QueryRow(t.Context(), "SELECT stock FROM skus WHERE id='sku'").Scan(&stock); err != nil || stock != 7 {
		t.Fatalf("SQL stock = %d (%v), want 7", stock, err)
	}
	m := r.metrics.Drain().Counters
	if m[r.counter("confirm")] != 1 || m[r.counter("cancel")] != 2 || m[r.counter("refund")] != 1 || refunds.Load() != 1 {
		t.Fatalf("unexpected repair counts: %v, provider refunds = %d", m, refunds.Load())
	}
}

func testReconciler(t *testing.T, cfg Config, payURL string) *Reconciler {
	t.Helper()
	_, dsn := testpg.Start(t, 12)
	var addr, password string
	if cfg.Stock != nil && cfg.Stock.Kind == "cache_kv" {
		addr, password = testinfra.Valkey(t)
	}
	r, err := New(t.Context(), cfg, func(k string) string {
		return map[string]string{
			"FAILCRAFT_DSN": dsn, "FAILCRAFT_VALKEY": addr,
			"FAILCRAFT_VALKEY_PASSWORD": password, "FAILCRAFT_PAY_URL": payURL,
		}[k]
	})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(r.Close)
	return r
}

func execSQL(t *testing.T, r *Reconciler, query string, args ...any) {
	t.Helper()
	if _, err := r.db.Exec(t.Context(), query, args...); err != nil {
		t.Fatal(err)
	}
}

func insertOrder(t *testing.T, r *Reconciler, status string, qty int, age time.Duration) {
	t.Helper()
	created := time.Now().Add(-age)
	execSQL(t, r, `INSERT INTO orders(req,attempt,buyer,sku,qty,key,status,created_at)
VALUES(1,1,1,'sku',$1,$2,$3,$4)`, qty, strconv.FormatInt(created.UnixNano(), 10), status, created)
}
