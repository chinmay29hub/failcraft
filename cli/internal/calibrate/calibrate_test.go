package calibrate

import (
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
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

func TestHTTPHopDividesTheRoundTripByItsHops(t *testing.T) {
	var gets atomic.Int32
	ts := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Method+" "+r.URL.Path != "GET /healthz" {
			http.NotFound(w, r)
			return
		}
		gets.Add(1)
		time.Sleep(20 * time.Millisecond)
	}))
	defer ts.Close()
	m, err := HTTPHop(t.Context(), ts.Client(), ts.URL, 2, 5)
	if err != nil {
		t.Fatal(err)
	}
	// each 20 ms round trip crossed two hops: at least 10 ms each, and under 20 ms unless the
	// machine adds over 20 ms per request (a slow -race run adds a few)
	if m.Component != "http" || m.Metric != "hop_ns" || m.Latency.Count != 5 || gets.Load() != 5 ||
		m.Latency.P50Ns < 10_000_000 || m.Latency.P50Ns >= 20_000_000 {
		t.Fatalf("measurement = %+v, gets %d", m, gets.Load())
	}
	if _, err := HTTPHop(t.Context(), ts.Client(), ts.URL+"/missing", 2, 1); err == nil {
		t.Fatal("a 404 must fail the measurement")
	}
	if _, err := HTTPHop(t.Context(), ts.Client(), ts.URL, 0, 1); err == nil {
		t.Fatal("zero hops must be rejected")
	}
}

func TestLBHops(t *testing.T) {
	box := func(id, kind string) string { return `{"id":"` + id + `","kind":"` + kind + `"}` }
	link := func(from, to string) string { return `{"from":"` + from + `","to":"` + to + `","role":"http"}` }
	for _, tt := range []struct {
		name  string
		boxes []string
		links []string
		want  int
	}{
		{"lb to checkout", []string{box("buyers", "buyers"), box("lb", "load_balancer"), box("co", "checkout")},
			[]string{link("buyers", "lb"), link("lb", "co")}, 2},
		{"two balancers", []string{box("lb", "load_balancer"), box("lb2", "load_balancer"), box("co", "checkout")},
			[]string{link("lb", "lb2"), link("lb2", "co")}, 3},
		{"gateway in front", []string{box("gw", "gateway"), box("lb", "load_balancer"), box("co", "checkout")},
			[]string{link("gw", "lb"), link("lb", "co")}, 0},
		{"service mesh", []string{box("lb", "load_balancer"), box("co", "checkout"), box("mesh", "service_mesh")},
			[]string{link("lb", "co")}, 0},
		{"no balancer", []string{box("buyers", "buyers"), box("co", "checkout")}, []string{link("buyers", "co")}, 0},
		{"limiter after lb", []string{box("lb", "load_balancer"), box("rl", "rate_limiter"), box("co", "checkout")},
			[]string{link("lb", "rl"), link("rl", "co")}, 0},
		{"loop", []string{box("lb", "load_balancer"), box("lb2", "load_balancer")}, []string{link("lb", "lb2"), link("lb2", "lb")}, 0},
	} {
		d, err := flashsale.ParseDesign([]byte(`{"boxes":[` + strings.Join(tt.boxes, ",") + `],"links":[` + strings.Join(tt.links, ",") + `]}`))
		if err != nil {
			t.Fatal(err)
		}
		if got := LBHops(d); got != tt.want {
			t.Errorf("%s: LBHops = %d, want %d", tt.name, got, tt.want)
		}
	}
}
