package faults

import (
	"encoding/json"
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync"
	"testing"
)

type rec struct{ Method, Path, Body string }

func TestSetUpstreamChecksAmbiguousUpdate(t *testing.T) {
	for _, tc := range []struct {
		upstream string
		changed  bool
	}{{"kv-r0:6379", true}, {"kv:6379", false}} {
		t.Run(tc.upstream, func(t *testing.T) {
			server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
				if r.Method == http.MethodPost {
					http.Error(w, "the proxy update did not answer", http.StatusGatewayTimeout)
					return
				}
				if r.Method != http.MethodGet || r.URL.Path != "/proxies/stock_store-kv" {
					t.Errorf("unexpected readback request: %s %s", r.Method, r.URL.Path)
				}
				_ = json.NewEncoder(w).Encode(map[string]string{"upstream": tc.upstream})
			}))
			defer server.Close()
			client := Toxiproxy{Base: server.URL}
			err := client.SetUpstream(t.Context(), "stock_store-kv", "kv-r0:6379")
			if (err == nil) != tc.changed {
				t.Fatalf("update error = %v, observed new route = %t", err, tc.changed)
			}
		})
	}
}

func recorder(t *testing.T, status int, reply string) (*Toxiproxy, func() []rec) {
	t.Helper()
	var mu sync.Mutex
	var got []rec
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		b, _ := io.ReadAll(r.Body)
		mu.Lock()
		got = append(got, rec{r.Method, r.URL.EscapedPath(), string(b)})
		mu.Unlock()
		w.WriteHeader(status)
		_, _ = io.WriteString(w, reply)
	}))
	t.Cleanup(srv.Close)
	return &Toxiproxy{Base: srv.URL, HTTP: srv.Client()}, func() []rec {
		mu.Lock()
		defer mu.Unlock()
		return append([]rec(nil), got...)
	}
}

func sameJSON(t *testing.T, got, want string) {
	t.Helper()
	var g, w any
	if err := json.Unmarshal([]byte(got), &g); err != nil {
		t.Fatalf("body %q: %v", got, err)
	}
	if err := json.Unmarshal([]byte(want), &w); err != nil {
		t.Fatal(err)
	}
	gb, _ := json.Marshal(g)
	wb, _ := json.Marshal(w)
	if string(gb) != string(wb) {
		t.Errorf("body %s, want %s", gb, wb)
	}
}

func TestToxiproxyRequests(t *testing.T) {
	tx, got := recorder(t, 200, "{}")
	ctx := t.Context()
	name, err := tx.AddLatency(ctx, "stock_store-pg", 250, 20)
	if err != nil || name == "" {
		t.Fatalf("AddLatency = %q, %v", name, err)
	}
	if err := tx.RemoveToxic(ctx, "stock_store-pg", name); err != nil {
		t.Fatal(err)
	}
	if err := tx.SetEnabled(ctx, "payment_provider-pay", false); err != nil {
		t.Fatal(err)
	}
	if err := tx.Reset(ctx); err != nil {
		t.Fatal(err)
	}
	rs := got()
	if len(rs) != 4 {
		t.Fatalf("%d requests: %+v", len(rs), rs)
	}
	want := []struct{ method, path, body string }{
		{"POST", "/proxies/stock_store-pg/toxics", `{"name":"` + name + `","type":"latency","stream":"downstream","toxicity":1,"attributes":{"latency":250,"jitter":20}}`},
		{"DELETE", "/proxies/stock_store-pg/toxics/" + name, ""},
		{"POST", "/proxies/payment_provider-pay", `{"enabled":false}`},
		{"POST", "/reset", ""},
	}
	for i, w := range want {
		if rs[i].Method != w.method || rs[i].Path != w.path {
			t.Errorf("request %d = %s %s, want %s %s", i, rs[i].Method, rs[i].Path, w.method, w.path)
		}
		if w.body == "" {
			if rs[i].Body != "" {
				t.Errorf("request %d has body %q", i, rs[i].Body)
			}
			continue
		}
		sameJSON(t, rs[i].Body, w.body)
	}
	n2, _ := tx.AddLatency(ctx, "stock_store-pg", 1, 0)
	if n2 == name {
		t.Errorf("two latency toxics share the name %q", name)
	}
}

func TestToxiproxyErrorCarriesBody(t *testing.T) {
	tx, _ := recorder(t, 404, `{"error":"proxy not found"}`)
	err := tx.SetEnabled(t.Context(), "nope", true)
	if err == nil || !strings.Contains(err.Error(), "proxy not found") || !strings.Contains(err.Error(), "404") {
		t.Fatalf("err = %v", err)
	}
	if _, err := tx.AddLatency(t.Context(), "nope", 1, 0); err == nil || !strings.Contains(err.Error(), "proxy not found") {
		t.Fatalf("AddLatency err = %v", err)
	}
}

// A pod that was killed leaves its proxies' connections half open: Bounce disables and enables each proxy that
// points at the store, and no other.
func TestBounceDropsConnectionsOfTheStoresProxies(t *testing.T) {
	tx, got := recorder(t, 200, `{"queue_consumer-orders":{"upstream":"orders:4222"},"stock_store-kv":{"upstream":"kv:6379"}}`)
	if err := tx.Bounce(t.Context(), "orders:4222"); err != nil {
		t.Fatal(err)
	}
	var posts []string
	for _, r := range got() {
		if r.Method == "POST" {
			posts = append(posts, r.Path+" "+r.Body)
		}
	}
	want := []string{`/proxies/queue_consumer-orders {"enabled":false}`, `/proxies/queue_consumer-orders {"enabled":true}`}
	if strings.Join(posts, "|") != strings.Join(want, "|") {
		t.Fatalf("posts %q, want %q", posts, want)
	}
}
