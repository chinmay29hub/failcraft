package fakepay

import (
	"bytes"
	"context"
	"encoding/json"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"strings"
	"sync"
	"testing"
	"testing/synctest"
	"time"
)

type asyncVectors struct {
	Version int         `json:"version"`
	Cases   []asyncCase `json:"cases"`
}

type asyncCase struct {
	Name   string          `json:"name"`
	Seed   string          `json:"seed"`
	Config json.RawMessage `json:"config"`
	Steps  []asyncStep     `json:"steps"`
}

type asyncStep struct {
	Op            string          `json:"op"`
	Key           string          `json:"key"`
	Order         uint64          `json:"order"`
	Buyer         uint32          `json:"buyer"`
	Amount        uint64          `json:"amount"`
	CaptureMethod string          `json:"capture_method"`
	Payment       string          `json:"payment"`
	Ms            int             `json:"ms"`
	FailNext      int             `json:"fail_next"`
	Seed          string          `json:"seed"`
	Expect        json.RawMessage `json:"expect"`
}

type hookExpect struct {
	Type    string `json:"type"`
	Payment string `json:"payment"`
}

type snapHook struct {
	Event     string `json:"event"`
	Type      string `json:"type"`
	Payment   string `json:"payment"`
	Copies    int    `json:"copies"`
	Delivered bool   `json:"delivered"`
}

type asyncSnapExpect struct {
	Payments []struct {
		Key    string `json:"key"`
		Status string `json:"status"`
	} `json:"payments"`
	Inflight  int         `json:"inflight"`
	Scheduled int         `json:"scheduled"`
	Webhooks  *[]snapHook `json:"webhooks"`
}

// receiver is the in-process webhook endpoint: it answers 500 to the next failNext deliveries, else 200 and logs the event.
type receiver struct {
	mu       sync.Mutex
	failNext int
	got      []hookExpect
}

func (rc *receiver) RoundTrip(r *http.Request) (*http.Response, error) {
	var ev struct {
		Type    string `json:"type"`
		Payment struct {
			ID string `json:"id"`
		} `json:"payment"`
	}
	err := json.NewDecoder(r.Body).Decode(&ev)
	_ = r.Body.Close()
	rc.mu.Lock()
	defer rc.mu.Unlock()
	code := http.StatusOK
	switch {
	case err != nil || r.Method != http.MethodPost || r.URL.String() != "http://receiver/hooks":
		code = http.StatusBadRequest
	case rc.failNext > 0:
		rc.failNext--
		code = http.StatusInternalServerError
	default:
		rc.got = append(rc.got, hookExpect{ev.Type, ev.Payment.ID})
	}
	return &http.Response{StatusCode: code, Body: io.NopCloser(strings.NewReader("")), Header: http.Header{}, Request: r}, nil
}

// call runs one request through the handler with a recorder (no network).
func call(h http.Handler, method, path, key string, body any) (int, []byte) {
	var rd io.Reader
	if body != nil {
		b, _ := json.Marshal(body)
		rd = bytes.NewReader(b)
	}
	req := httptest.NewRequestWithContext(context.Background(), method, path, rd)
	if key != "" {
		req.Header.Set("Idempotency-Key", key)
	}
	rec := httptest.NewRecorder()
	h.ServeHTTP(rec, req)
	return rec.Code, rec.Body.Bytes()
}

func readAsyncVectors(t *testing.T) asyncVectors {
	t.Helper()
	raw, err := os.ReadFile("../../../testdata/conformance/fakepay-async.json")
	if err != nil {
		t.Fatal(err)
	}
	var v asyncVectors
	strictUnmarshal(t, raw, &v)
	if v.Version != 1 || len(v.Cases) != 12 {
		t.Fatalf("version %d, %d cases", v.Version, len(v.Cases))
	}
	return v
}

func TestAsyncConformanceVectors(t *testing.T) {
	for _, c := range readAsyncVectors(t).Cases {
		t.Run(c.Name, func(t *testing.T) {
			synctest.Test(t, func(t *testing.T) { runAsyncCase(t, c) })
		})
	}
}

func runAsyncCase(t *testing.T, c asyncCase) {
	cfg, err := ParseConfig(c.Config)
	if err != nil {
		t.Fatal(err)
	}
	s := New(cfg)
	rc := &receiver{}
	s.hooks.Transport = rc
	h := s.Handler()
	if code, b := call(h, http.MethodPost, "/admin/reset", "", map[string]string{"seed": c.Seed}); code != 200 {
		t.Fatalf("reset: %d %s", code, b)
	}
	bodies := make([][]byte, len(c.Steps))
	for i, st := range c.Steps {
		var code int
		var body []byte
		switch st.Op {
		case "pay":
			req := map[string]any{"order": st.Order, "buyer": max(st.Buyer, 1), "amount": st.Amount}
			if st.CaptureMethod != "" {
				req["capture_method"] = st.CaptureMethod
			}
			code, body = call(h, http.MethodPost, "/v1/payments", st.Key, req)
		case "capture", "refund":
			code, body = call(h, http.MethodPost, "/v1/payments/"+st.Payment+"/"+st.Op, st.Key, nil)
		case "get":
			code, body = call(h, http.MethodGet, "/v1/payments/"+st.Payment, "", nil)
		case "wait":
			time.Sleep(time.Duration(st.Ms) * time.Millisecond)
		case "receiver":
			rc.mu.Lock()
			rc.failNext = st.FailNext
			rc.mu.Unlock()
		case "reset":
			if code, b := call(h, http.MethodPost, "/admin/reset", "", map[string]string{"seed": st.Seed}); code != 200 {
				t.Fatalf("step %d: reset %d %s", i, code, b)
			}
		case "webhooks":
			var want []hookExpect
			strictUnmarshal(t, st.Expect, &want)
			synctest.Wait()
			rc.mu.Lock()
			got := append([]hookExpect{}, rc.got...)
			rc.mu.Unlock()
			if len(got) != len(want) {
				t.Fatalf("step %d: webhooks %+v, want %+v", i, got, want)
			}
			for j := range want {
				if got[j] != want[j] {
					t.Fatalf("step %d: webhooks %+v, want %+v", i, got, want)
				}
			}
		case "snapshot":
			var want asyncSnapExpect
			strictUnmarshal(t, st.Expect, &want)
			checkSnapshot(t, i, h, want)
		default:
			t.Fatalf("step %d: unknown op %q", i, st.Op)
		}
		synctest.Wait()
		if st.Op == "pay" || st.Op == "capture" || st.Op == "refund" || st.Op == "get" {
			bodies[i] = body
			var e payExpect
			strictUnmarshal(t, st.Expect, &e)
			var got struct {
				Status string `json:"status"`
				Error  struct{ Code string }
			}
			_ = json.Unmarshal(body, &got)
			if code != e.Status || got.Error.Code != e.Code || got.Status != e.PaymentStatus {
				t.Fatalf("step %d (%s): got %d %s, want %+v", i, st.Op, code, body, e)
			}
			if e.SameBodyAs != nil && !bytes.Equal(body, bodies[*e.SameBodyAs]) {
				t.Fatalf("step %d: body %s differs from step %d: %s", i, body, *e.SameBodyAs, bodies[*e.SameBodyAs])
			}
		}
	}
}

func checkSnapshot(t *testing.T, i int, h http.Handler, want asyncSnapExpect) {
	t.Helper()
	code, body := call(h, http.MethodGet, "/admin/snapshot", "", nil)
	var snap struct {
		Payments  []struct{ Key, Status string }
		Inflight  int
		Scheduled int
		Webhooks  []snapHook
	}
	if err := json.Unmarshal(body, &snap); err != nil || code != 200 {
		t.Fatalf("step %d: snapshot %d %s %v", i, code, body, err)
	}
	if len(snap.Payments) != len(want.Payments) || snap.Inflight != want.Inflight || snap.Scheduled != want.Scheduled {
		t.Fatalf("step %d: snapshot %s, want %+v", i, body, want)
	}
	for j, p := range want.Payments {
		if snap.Payments[j].Key != p.Key || snap.Payments[j].Status != p.Status {
			t.Fatalf("step %d: payment %d is %+v, want %+v", i, j, snap.Payments[j], p)
		}
	}
	if want.Webhooks != nil {
		w := *want.Webhooks
		if len(snap.Webhooks) != len(w) {
			t.Fatalf("step %d: snapshot webhooks %+v, want %+v", i, snap.Webhooks, w)
		}
		for j := range w {
			if snap.Webhooks[j] != w[j] {
				t.Fatalf("step %d: snapshot webhooks %+v, want %+v", i, snap.Webhooks, w)
			}
		}
	}
}

// TestP6aVectorsUnchanged is TestConformanceVectors (fakepay_test.go): P6a's runner over testdata/conformance/fakepay.json, unchanged.

const b1Payment = `{"box_id":"pay","latency":{"kind":"constant","ns":1000000},"fail_prob":0.02,
 "error_prob":0.01,"unknown_outcome_prob":0.01,"rate_limit_per_s":100,
 "capture":{"kind":"delayed","after_ms":1000,"auto_void_ms":259200000},
 "pending":{"kind":"on","prob":0.1,"settle":{"kind":"constant","ns":60000000000},"settle_fail_prob":0.1,
            "status_check":{"first_after_ms":60000,"interval_ms":30000,"max_checks":3}},
 "webhooks":{"kind":"on","delay":{"kind":"constant","ns":1000000000},"duplicate_prob":0.1,
             "late_auth_prob":0.005,"late_auth_delay":{"kind":"constant","ns":600000000000}},
 "webhook_url":"http://lb:8080/webhooks/payments"}`

func TestConfigValidatesAsync(t *testing.T) {
	cfg, err := ParseConfig([]byte(b1Payment))
	if err != nil {
		t.Fatal(err)
	}
	if cfg.RateLimitPerS != 100 || cfg.Capture.Kind != "delayed" || cfg.Capture.AutoVoidMs != 259200000 ||
		cfg.Pending.Kind != "on" || cfg.Pending.Settle.Ns != 60e9 || cfg.Pending.StatusCheck.MaxChecks != 3 ||
		cfg.Webhooks.Kind != "on" || cfg.Webhooks.DuplicateProb != 0.1 || cfg.WebhookURL != "http://lb:8080/webhooks/payments" {
		t.Fatalf("got %+v", cfg)
	}
	p6a := `{"box_id":"pay","latency":{"kind":"constant","ns":0},"fail_prob":0,"error_prob":0,"unknown_outcome_prob":0`
	for name, bad := range map[string]string{
		"pending on without settle": p6a + `,"pending":{"kind":"on","prob":0.1,"settle_fail_prob":0,"status_check":{"first_after_ms":1,"interval_ms":1,"max_checks":1}}}`,
		"webhooks on without url":   p6a + `,"webhooks":{"kind":"on","delay":{"kind":"constant","ns":0},"duplicate_prob":0,"late_auth_prob":0,"late_auth_delay":{"kind":"constant","ns":0}}}`,
		"ftp webhook url":           strings.Replace(b1Payment, "http://lb:8080/webhooks/payments", "ftp://x", 1),
		"url with webhooks off":     p6a + `,"webhook_url":"http://lb/x"}`,
		"pending off with a field":  p6a + `,"pending":{"kind":"off","prob":0}}`,
		"unknown capture kind":      p6a + `,"capture":{"kind":"later"}}`,
		"capture field unknown":     p6a + `,"capture":{"kind":"immediate","after_ms":1}}`,
		"duplicate_prob above 1":    strings.Replace(b1Payment, `"duplicate_prob":0.1`, `"duplicate_prob":1.5`, 1),
		"auto_void_ms zero":         strings.Replace(b1Payment, `"auto_void_ms":259200000`, `"auto_void_ms":0`, 1),
	} {
		if _, err := ParseConfig([]byte(bad)); err == nil {
			t.Errorf("%s: accepted", name)
		}
	}
	// The P6a fixture still decodes strictly, with every async knob off.
	raw, err := os.ReadFile("../../../testdata/real/fakepay-config.json")
	if err != nil {
		t.Fatal(err)
	}
	if cfg, err := ParseConfig(raw); err != nil || cfg.Pending.Kind == "on" || cfg.Webhooks.Kind == "on" || cfg.Capture.Kind == "delayed" || cfg.RateLimitPerS != 0 {
		t.Fatalf("P6a fixture: %+v %v", cfg, err)
	}
}

func TestAdminConfigGetRoundTrips(t *testing.T) {
	for _, raw := range []string{b1Payment, `{"box_id":"pay","latency":{"kind":"uniform","min_ns":1,"max_ns":9},"fail_prob":0.5,"error_prob":0,"unknown_outcome_prob":0}`} {
		cfg, err := ParseConfig([]byte(raw))
		if err != nil {
			t.Fatal(err)
		}
		h := New(cfg).Handler()
		code, first := call(h, http.MethodGet, "/admin/config", "", nil)
		if code != 200 || bytes.Contains(first, []byte("box_id")) {
			t.Fatalf("GET: %d %s", code, first)
		}
		if code, b := call(h, http.MethodPost, "/admin/config", "", json.RawMessage(first)); code != 200 {
			t.Fatalf("POST: %d %s", code, b)
		}
		if _, second := call(h, http.MethodGet, "/admin/config", "", nil); !bytes.Equal(first, second) {
			t.Fatalf("round trip changed the config:\n%s\n%s", first, second)
		}
	}
	h := New(Config{BoxID: "pay"}).Handler()
	if code, _ := call(h, http.MethodPost, "/admin/config", "", map[string]any{"webhooks": map[string]any{"kind": "on", "delay": map[string]any{"kind": "constant", "ns": 0}, "duplicate_prob": 0, "late_auth_prob": 0, "late_auth_delay": map[string]any{"kind": "constant", "ns": 0}}}); code != 400 {
		t.Fatalf("webhooks on without a url accepted: %d", code)
	}
}

func TestSnapshotListsAsyncStatuses(t *testing.T) {
	synctest.Test(t, func(t *testing.T) {
		cfg, err := ParseConfig([]byte(`{"box_id":"pay","latency":{"kind":"constant","ns":0},"fail_prob":0,"error_prob":0,"unknown_outcome_prob":0,
			"capture":{"kind":"delayed","after_ms":1000,"auto_void_ms":100000},
			"pending":{"kind":"on","prob":1,"settle":{"kind":"constant","ns":100000000000},"settle_fail_prob":0,"status_check":{"first_after_ms":1,"interval_ms":1,"max_checks":1}}}`))
		if err != nil {
			t.Fatal(err)
		}
		h := New(cfg).Handler()
		if code, b := call(h, http.MethodPost, "/v1/payments", "k1", map[string]any{"order": 1, "buyer": 1, "amount": 1}); code != 202 {
			t.Fatalf("pending pay: %d %s", code, b)
		}
		if code, b := call(h, http.MethodPost, "/admin/config", "", map[string]any{"pending": map[string]string{"kind": "off"}}); code != 200 {
			t.Fatalf("config: %d %s", code, b)
		}
		if code, b := call(h, http.MethodPost, "/v1/payments", "k2", map[string]any{"order": 2, "buyer": 1, "amount": 1, "capture_method": "manual"}); code != 200 {
			t.Fatalf("manual pay: %d %s", code, b)
		}
		checkSnapshot(t, 0, h, asyncSnapExpect{
			Payments: []struct {
				Key    string `json:"key"`
				Status string `json:"status"`
			}{{"k1", "pending"}, {"k2", "authorized"}},
			Inflight: 0, Scheduled: 1,
		})
		// Same key, different capture_method: the fingerprint differs.
		if code, b := call(h, http.MethodPost, "/v1/payments", "k2", map[string]any{"order": 2, "buyer": 1, "amount": 1}); code != 400 || !bytes.Contains(b, []byte("idempotency_key_reuse")) {
			t.Fatalf("capture_method not in the fingerprint: %d %s", code, b)
		}
		if code, _ := call(h, http.MethodPost, "/v1/payments", "k3", map[string]any{"order": 3, "buyer": 1, "amount": 1, "capture_method": "later"}); code != 400 {
			t.Fatalf("bad capture_method: %d", code)
		}
	})
}

func TestListPaymentsByOrder(t *testing.T) {
	s := New(Config{BoxID: "pay"})
	h := s.Handler()
	for i, k := range []string{"a", "b", "c"} {
		if code, b := call(h, http.MethodPost, "/v1/payments", k, map[string]any{"order": 1 + i%2, "buyer": 1, "amount": 5}); code != 200 {
			t.Fatalf("pay %s: %d %s", k, code, b)
		}
	}
	code, body := call(h, http.MethodGet, "/v1/payments?order=1", "", nil)
	want := `{"data":[{"id":"pay_1","order":1,"buyer":1,"amount":5,"status":"captured"},{"id":"pay_3","order":1,"buyer":1,"amount":5,"status":"captured"}]}`
	if code != 200 || strings.TrimSpace(string(body)) != want {
		t.Fatalf("got %d %s", code, body)
	}
	if code, body := call(h, http.MethodGet, "/v1/payments?order=7", "", nil); code != 200 || strings.TrimSpace(string(body)) != `{"data":[]}` {
		t.Fatalf("no match: %d %s", code, body)
	}
	if code, _ := call(h, http.MethodGet, "/v1/payments?order=x", "", nil); code != 400 {
		t.Fatalf("bad order: %d", code)
	}
	s.mu.Lock()
	s.st.add("in-flight", payReq{Order: 7, Amount: 5}, 0)
	s.mu.Unlock()
	if code, body := call(h, http.MethodGet, "/v1/payments?order=7", "", nil); code != 200 || strings.TrimSpace(string(body)) != `{"data":[]}` {
		t.Fatalf("in flight included by default: %d %s", code, body)
	}
	if code, body := call(h, http.MethodGet, "/v1/payments?order=7&include_in_flight=true", "", nil); code != 200 || !bytes.Contains(body, []byte(`"status":"in_flight"`)) {
		t.Fatalf("in flight missing from status lookup: %d %s", code, body)
	}
}
