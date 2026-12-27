package checkout

import (
	"encoding/json"
	"hash/fnv"
	"math/rand/v2"
	"net/http"
	"net/http/httptest"
	"os"
	"reflect"
	"strings"
	"testing"
	"time"

	"github.com/chinmay29hub/failcraft/services/internal/dist"
)

func TestResetBodyRejectsUnknownField(t *testing.T) {
	s := &Server{}
	r := httptest.NewRequestWithContext(t.Context(), http.MethodPost, "/admin/reset", strings.NewReader(`{"seed":"0000000000000001","bogus":1}`))
	w := httptest.NewRecorder()
	s.reset(w, r)
	if w.Code != http.StatusBadRequest {
		t.Fatalf("reset status = %d, want 400", w.Code)
	}
}

func TestConfigFixtureDecodesStrictly(t *testing.T) {
	raw, err := os.ReadFile("../../../testdata/real/checkout-config.json")
	if err != nil {
		t.Fatal(err)
	}
	cfg, err := LoadConfig(raw)
	if err != nil {
		t.Fatal(err)
	}
	if s, err := ParseStrategy(cfg.Store.Strategy); err != nil || s != (Strategy{Kind: "naive_rmw"}) {
		t.Errorf("strategy %s = %+v, %v; want naive_rmw", cfg.Store.Strategy, s, err)
	}
	cfg.Store.Strategy = nil
	want := Config{
		BoxID:   "checkout",
		Replica: 1,
		Checkout: CheckoutBox{
			Replicas: 2, ThreadsPerReplica: 8, PoolSize: 10,
			AppTime:           dist.Dist{Kind: "log_normal", MedianNs: 2_000_000, Sigma: 0.5},
			PerUserLimitCheck: "none",
			DBTimeoutMS:       1000,
			Retry:             RetryPolicy{MaxAttempts: 3, Backoff: Backoff{Kind: "full_jitter", BaseMS: 5, CapMS: 50}},
		},
		Store:   StoreLink{BoxID: "pg", Isolation: "read_committed"},
		Payment: &PaymentLink{BoxID: "pay", URL: "http://fc-toxiproxy:18080", TimeoutMS: 1000},
	}
	if !reflect.DeepEqual(cfg, want) {
		t.Errorf("got  %+v\nwant %+v", cfg, want)
	}

	s := string(raw)
	for name, bad := range map[string]string{
		"top-level extra field": `{"extra": 1,` + s[1:],
		"nested extra field":    strings.Replace(s, `"replicas":`, `"extra": 1, "replicas":`, 1),
		"zero threads":          strings.Replace(s, `"threads_per_replica": 8`, `"threads_per_replica": 0`, 1),
		"unknown backoff":       strings.Replace(s, `"full_jitter"`, `"jitter"`, 1),
		"unknown strategy":      strings.Replace(s, `"naive_rmw"`, `"naive"`, 1),
		"unknown isolation":     strings.Replace(s, `"read_committed"`, `"snapshot"`, 1),
		"unknown limit check":   strings.Replace(s, `"per_user_limit_check": "none"`, `"per_user_limit_check": "some"`, 1),
		"payment url scheme":    strings.Replace(s, `http://fc-toxiproxy`, `file://fc-toxiproxy`, 1),
	} {
		if bad == s {
			t.Fatalf("%s: replacement did not apply", name)
		}
		if _, err := LoadConfig([]byte(bad)); err == nil {
			t.Errorf("%s: accepted", name)
		}
	}
}

func TestBackoffDelay(t *testing.T) {
	const ms = time.Millisecond
	expo := Backoff{Kind: "exponential", BaseMS: 5, CapMS: 50}
	for _, c := range []struct {
		b    Backoff
		n    int
		want time.Duration
	}{
		{Backoff{Kind: "none"}, 3, 0},
		{Backoff{Kind: "fixed", MS: 7}, 5, 7 * ms},
		{expo, 1, 5 * ms},
		{expo, 3, 20 * ms},
		{expo, 4, 40 * ms},
		{expo, 5, 50 * ms},
		{expo, 1000, 50 * ms},
	} {
		if got := c.b.delay(c.n, nil); got != c.want {
			t.Errorf("%+v delay(%d) = %v, want %v", c.b, c.n, got, c.want)
		}
	}
	jitter := Backoff{Kind: "full_jitter", BaseMS: 5, CapMS: 50}
	rng := rand.New(rand.NewPCG(1, 2)) //nolint:gosec // test determinism
	seen := map[time.Duration]bool{}
	for range 2000 {
		d := jitter.delay(2, rng) // uniform over 0..10 ms
		if d < 0 || d > 10*ms || d%ms != 0 {
			t.Fatalf("full_jitter delay(2) = %v, want whole ms in [0, 10ms]", d)
		}
		seen[d] = true
	}
	if len(seen) != 11 {
		t.Errorf("full_jitter delay(2) hit %d of 11 values", len(seen))
	}
	if d := jitter.delay(1000, rng); d > 50*ms {
		t.Errorf("full_jitter delay(1000) = %v, want ≤ cap", d)
	}
}

func TestReplicaSeed(t *testing.T) {
	fnv64a := func(s string) uint64 {
		h := fnv.New64a()
		_, _ = h.Write([]byte(s))
		return h.Sum64()
	}
	if got, err := ReplicaSeed(Config{Replica: 2}); err != nil || got != 2 {
		t.Errorf("replica 2 = %d, %v; want 2", got, err)
	}
	if got, err := ReplicaSeed(Config{Replica: 2, PodName: "x"}); err != nil || got != 2 {
		t.Errorf("replica wins over pod name: %d, %v; want 2", got, err)
	}
	a, err := ReplicaSeed(Config{PodName: "checkout-7d9-abc"})
	if err != nil || a != fnv64a("checkout-7d9-abc") {
		t.Errorf("pod seed = %d, %v; want fnv64a", a, err)
	}
	if b, _ := ReplicaSeed(Config{PodName: "checkout-7d9-abd"}); a == b {
		t.Error("distinct pod names share a seed")
	}
	if _, err := ReplicaSeed(Config{}); err == nil || !strings.Contains(err.Error(), "FAILCRAFT_POD_NAME") {
		t.Errorf("empty config error = %v, want FAILCRAFT_POD_NAME", err)
	}
}

func TestPaymentLinkValues(t *testing.T) {
	base := func() Config {
		return Config{BoxID: "checkout", Replica: 1, Checkout: CheckoutBox{
			ThreadsPerReplica: 1, PoolSize: 1, AppTime: dist.Dist{Kind: "constant"}, PerUserLimitCheck: "none",
			DBTimeoutMS: 1000, Retry: RetryPolicy{MaxAttempts: 1, Backoff: Backoff{Kind: "none"}},
		}, Store: StoreLink{Strategy: []byte(`{"kind":"naive_rmw"}`), Isolation: "read_committed"},
			Payment: &PaymentLink{BoxID: "pay", URL: "http://pay:1", TimeoutMS: 1000}}
	}
	for _, capture := range []string{"", "immediate", "delayed"} {
		c := base()
		c.Payment.Capture, c.Payment.CaptureAfterMS = capture, 100
		if err := c.validate(); err != nil {
			t.Errorf("capture %q: %v", capture, err)
		}
	}
	for name, c := range map[string]struct {
		edit func(*Config)
		want string
	}{
		"capture later":         {func(c *Config) { c.Payment.Capture = "later" }, "unknown capture later"},
		"delayed without after": {func(c *Config) { c.Payment.Capture = "delayed" }, "capture_after_ms"},
		"interval 0, 2 checks":  {func(c *Config) { c.Payment.StatusCheck = &StatusCheck{FirstAfterMS: 10, MaxChecks: 2} }, "status_check"},
		"first_after 0":         {func(c *Config) { c.Payment.StatusCheck = &StatusCheck{IntervalMS: 10, MaxChecks: 2} }, "status_check"},
		"saga without payment": {func(c *Config) {
			c.Payment, c.Saga = nil, &SagaLink{BoxID: "saga", Address: "t:7233", Namespace: "failcraft", Callback: "http://checkout-1:8080"}
		}, "needs the saga's payment link"},
		"saga callback": {func(c *Config) {
			c.Saga = &SagaLink{BoxID: "saga", Address: "t:7233", Namespace: "failcraft", Callback: "checkout-1:8080"}
		}, "saga callback"},
		"saga address": {func(c *Config) { c.Saga = &SagaLink{BoxID: "saga", Namespace: "failcraft", Callback: "http://c:1"} }, "saga box_id, address"},
		"unknown payment backoff": {func(c *Config) {
			c.Checkout.PaymentRetry = &RetryPolicy{MaxAttempts: 2, Backoff: Backoff{Kind: "jitter"}}
		}, "unknown payment_retry backoff kind jitter"},
	} {
		cfg := base()
		c.edit(&cfg)
		if err := cfg.validate(); err == nil || !strings.Contains(err.Error(), c.want) {
			t.Errorf("%s: error %v, want %q", name, err, c.want)
		}
	}
	ok := base()
	ok.Checkout.PaymentRetry = &RetryPolicy{MaxAttempts: 3, Backoff: Backoff{Kind: "fixed", MS: 10}}
	ok.Payment.StatusCheck = &StatusCheck{FirstAfterMS: 150, IntervalMS: 100, MaxChecks: 3}
	ok.Saga = &SagaLink{BoxID: "saga", Address: "t:7233", Namespace: "failcraft", Callback: "http://checkout-1:8080"}
	if err := ok.validate(); err != nil {
		t.Errorf("valid retry and status_check: %v", err)
	}
	raw, err := os.ReadFile("../../../testdata/real/checkout-config.json")
	if err != nil {
		t.Fatal(err)
	}
	if _, err := LoadConfig(raw); err != nil {
		t.Errorf("P6a fixture: %v", err)
	}
	full := `{"box_id":"pay","url":"http://pay:1","timeout_ms":1000,"capture":"delayed","capture_after_ms":100,` +
		`"status_check":{"first_after_ms":150,"interval_ms":100,"max_checks":3}}`
	var p PaymentLink
	dec := json.NewDecoder(strings.NewReader(full))
	dec.DisallowUnknownFields()
	if err := dec.Decode(&p); err != nil || *p.StatusCheck != (StatusCheck{150, 100, 3}) || p.CaptureAfterMS != 100 {
		t.Errorf("decode %s = %+v, %v", full, p, err)
	}
}
