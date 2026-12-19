package calibrate

import (
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync"
	"testing"
)

const storedConfig = `{"latency":{"kind":"constant","ns":7},"fail_prob":0.25,"error_prob":0,"unknown_outcome_prob":0,"rate_limit_per_s":9,"capture":{"kind":"immediate"},"pending":{"kind":"off"},"webhooks":{"kind":"off"}}`

// fakeFakepay serves GET/POST /admin/config and POST /v1/payments (status payStatus) and records what it saw.
type fakeFakepay struct {
	mu        sync.Mutex
	posts     []string // POST /admin/config bodies
	payments  int
	payStatus int
	keys      []string
}

func (f *fakeFakepay) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	f.mu.Lock()
	defer f.mu.Unlock()
	switch r.Method + " " + r.URL.Path {
	case "GET /admin/config":
		_, _ = io.WriteString(w, storedConfig)
	case "POST /admin/config":
		b, _ := io.ReadAll(r.Body)
		f.posts = append(f.posts, string(b))
	case "POST /v1/payments":
		f.payments++
		f.keys = append(f.keys, r.Header.Get("Idempotency-Key"))
		w.WriteHeader(f.payStatus)
	default:
		http.NotFound(w, r)
	}
}

func TestFakepayOverheadKeysAreFresh(t *testing.T) {
	f := &fakeFakepay{payStatus: http.StatusOK}
	ts := httptest.NewServer(f)
	defer ts.Close()
	for range 2 {
		if _, err := FakepayOverhead(t.Context(), ts.Client(), ts.URL, 3); err != nil {
			t.Fatal(err)
		}
	}
	f.mu.Lock()
	defer f.mu.Unlock()
	seen := make(map[string]bool)
	for _, key := range f.keys {
		if !strings.HasPrefix(key, "calib-") || seen[key] {
			t.Fatalf("invalid or repeated payment key %q in %v", key, f.keys)
		}
		seen[key] = true
	}
	if len(seen) != 6 {
		t.Fatalf("keys = %v, want six", f.keys)
	}
}

func TestFakepayOverheadRestoresConfig(t *testing.T) {
	f := &fakeFakepay{payStatus: 200}
	ts := httptest.NewServer(f)
	defer ts.Close()

	m, err := FakepayOverhead(t.Context(), ts.Client(), ts.URL, 50)
	if err != nil {
		t.Fatal(err)
	}
	if len(f.posts) != 2 || f.posts[1] != storedConfig {
		t.Fatalf("config POSTs = %q, want 2 with the second equal to the GET body", f.posts)
	}
	if f.posts[0] == storedConfig {
		t.Errorf("the neutral config equals the stored one: %s", f.posts[0])
	}
	if f.payments != 50 || m.Latency.Count != 50 {
		t.Errorf("payments %d, Count %d, want 50", f.payments, m.Latency.Count)
	}
	if m.Component != "fakepay" || m.Metric != "overhead_ns" || m.Concurrency != 1 || m.OpsPerSec <= 0 {
		t.Errorf("measurement = %+v", m)
	}
}

func TestFakepayOverheadRestoresOnError(t *testing.T) {
	f := &fakeFakepay{payStatus: 500}
	ts := httptest.NewServer(f)
	defer ts.Close()

	if _, err := FakepayOverhead(t.Context(), ts.Client(), ts.URL, 5); err == nil {
		t.Fatal("want an error when a payment answers 500")
	}
	if len(f.posts) != 2 || f.posts[1] != storedConfig {
		t.Fatalf("config POSTs = %q, want the stored config posted back", f.posts)
	}
}

func TestBadConcurrency(t *testing.T) {
	for _, c := range [][2]int{{0, 10}, {5, 2}} {
		for name, err := range map[string]error{
			"ConditionalUpdate": func() error { _, err := ConditionalUpdate(t.Context(), nil, c[0], c[1]); return err }(),
			"LockHold":          func() error { _, err := LockHold(t.Context(), nil, c[0], c[1]); return err }(),
		} {
			if err == nil || err.Error() != "calibrate: need 1 ≤ concurrency ≤ ops" {
				t.Errorf("%s%v: err = %v", name, c, err)
			}
		}
	}
}
