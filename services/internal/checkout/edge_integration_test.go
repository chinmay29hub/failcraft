//go:build integration

package checkout

import (
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"strings"
	"sync"
	"testing"
	"time"
)

// post sends one raw checkout body and returns the status and body.
func (v srv) post(t *testing.T, key, body string) (int, string) {
	t.Helper()
	resp, err := send(t.Context(), v.url, key, fmt.Sprint(reqIDs.Add(1)), "1", body)
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = resp.Body.Close() }()
	raw, _ := io.ReadAll(resp.Body)
	return resp.StatusCode, string(raw)
}

// A quantity that is not a count the store can take is refused or sold out, never an order and never a stock change.
func TestEdgeQuantities(t *testing.T) {
	v := start(t, testConfig(), 5, nil)
	for name, c := range map[string]struct {
		qty  string
		code int
		out  string
	}{
		"negative":         {"-1", http.StatusBadRequest, "bad_request"},
		"fraction":         {"1.5", http.StatusBadRequest, "bad_request"},
		"string":           {`"2"`, http.StatusBadRequest, "bad_request"},
		"beyond uint32":    {"4294967296", http.StatusBadRequest, "bad_request"},
		"max uint32":       {"4294967295", http.StatusConflict, "sold_out"},
		"more than stock":  {"6", http.StatusConflict, "sold_out"},
		"exactly the rest": {"5", http.StatusOK, ""},
	} {
		code, raw := v.post(t, "k-"+name[:3]+fmt.Sprint(len(name)), fmt.Sprintf(`{"buyer":1,"sku":%q,"qty":%s}`, sku, c.qty))
		if code != c.code || (c.out != "" && !strings.Contains(raw, c.out)) {
			t.Errorf("%s: %d %s, want %d %s", name, code, raw, c.code, c.out)
		}
	}
	if n, stock := v.orders(t, "true"), v.stock(t); n != 1 || stock != 0 {
		t.Errorf("%d orders and stock %d, want only the qty-5 order and stock 0", n, stock)
	}
}

func TestEdgeZeroStockSellsNothing(t *testing.T) {
	v := start(t, testConfig(), 0, nil)
	for i := range 3 {
		if code, r, raw := v.buy(t, fmt.Sprintf("z%d", i), uint32(i+1)); code != http.StatusConflict || r.Outcome != "sold_out" {
			t.Fatalf("buy %d: %d %s, want 409 sold_out", i, code, raw)
		}
	}
	if n, stock := v.orders(t, "status <> 'cancelled'"), v.stock(t); n != 0 || stock != 0 {
		t.Errorf("%d live orders, stock %d, want 0 and 0", n, stock)
	}
}

// Many requests with one idempotency key and one request id are one order: one winner, the rest replay its answer.
func TestEdgeConcurrentSameKeyMakesOneOrder(t *testing.T) {
	cfg := testConfig()
	cfg.Checkout.Idempotency = true
	v := start(t, cfg, 10, payCfg(20, 0))
	const n = 25
	var wg sync.WaitGroup
	gate := make(chan struct{})
	orderIDs := make([]uint64, n)
	for i := range n {
		wg.Go(func() {
			<-gate
			resp, err := send(t.Context(), v.url, "same-key", "777", "1", fmt.Sprintf(`{"buyer":1,"sku":%q,"qty":1}`, sku))
			if err != nil {
				t.Error(err)
				return
			}
			defer func() { _ = resp.Body.Close() }()
			raw, _ := io.ReadAll(resp.Body)
			if resp.StatusCode != http.StatusOK {
				t.Errorf("request %d: %d %s", i, resp.StatusCode, raw)
			}
			var r reply
			_ = json.Unmarshal(raw, &r)
			orderIDs[i] = r.OrderID
		})
	}
	close(gate)
	wg.Wait()
	for _, id := range orderIDs {
		if id == 0 || id != orderIDs[0] {
			t.Fatalf("order ids %v: want one id for every request", orderIDs)
		}
	}
	if orders, stock := v.orders(t, "true"), v.stock(t); orders != 1 || stock != 9 {
		t.Errorf("%d orders, stock %d, want 1 and 9", orders, stock)
	}
}

// The store goes away mid-service: requests answer a clear 503 error outcome quickly (no hang, no panic, no phantom
// order), and service resumes when it is back.
func TestEdgeStoreDownThenBack(t *testing.T) {
	v := start(t, testConfig(), 10, nil)
	if code, r, raw := v.buy(t, "before", 1); code != http.StatusOK || r.Outcome != "ok" {
		t.Fatalf("before: %d %s", code, raw)
	}
	v.exec(t, "ALTER ROLE failcraft_app NOLOGIN")
	v.exec(t, "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE usename = 'failcraft_app'")
	start := time.Now()
	code, r, raw := v.buy(t, "during", 2)
	if code != http.StatusServiceUnavailable || r.Outcome != "error" || r.Code == "" {
		t.Fatalf("during: %d %s, want 503 with an error code", code, raw)
	}
	if d := time.Since(start); d > 10*time.Second {
		t.Errorf("the failure took %s", d)
	}
	if n := v.orders(t, "buyer = 2"); n != 0 {
		t.Errorf("%d orders for the failed buy", n)
	}
	v.exec(t, "ALTER ROLE failcraft_app LOGIN")
	var last string
	for deadline := time.Now().Add(15 * time.Second); time.Now().Before(deadline); time.Sleep(200 * time.Millisecond) {
		var code int
		code, _, last = v.buy(t, fmt.Sprintf("after%d", time.Now().UnixNano()), 3)
		if code == http.StatusOK {
			return
		}
	}
	t.Fatalf("the service did not recover once the store was back: %s", last)
}
