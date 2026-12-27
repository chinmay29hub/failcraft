package checkout

import (
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"

	"github.com/chinmay29hub/failcraft/services/internal/svc"
)

func TestParseRelease(t *testing.T) {
	if r, err := ParseRelease("", ""); r != nil || err != nil {
		t.Fatalf("stable build: %v, %v", r, err)
	}
	if r, err := ParseRelease("dep", "0.25"); err != nil || r.Box != "dep" || r.FailRate != 0.25 {
		t.Fatalf("0.25: %+v, %v", r, err)
	}
	for _, rate := range []string{"x", "-0.1", "1.5", "NaN"} {
		if _, err := ParseRelease("dep", rate); err == nil {
			t.Errorf("rate %q accepted", rate)
		}
	}
	if _, err := ParseRelease("", "0.5"); err == nil {
		t.Error("a release without its box accepted")
	}
}

func TestBadReleaseFailsRequestsAndCountsThem(t *testing.T) {
	s := &Server{cfg: Config{BoxID: "checkout", Release: &Release{Box: "dep", FailRate: 1}}, metrics: svc.NewMetrics()}
	h := http.HandlerFunc(s.checkout)
	body := `{"buyer":1,"sku":"a","qty":1}`
	for range 3 {
		r := httptest.NewRequestWithContext(t.Context(), http.MethodPost, "/checkout", strings.NewReader(body))
		r.Header.Set("Idempotency-Key", "k1")
		r.Header.Set("X-Request-Id", "1")
		r.Header.Set("X-Attempt", "1")
		w := httptest.NewRecorder()
		h(w, r)
		if w.Code != http.StatusServiceUnavailable || !strings.Contains(w.Body.String(), `"code":"bad_release"`) {
			t.Fatalf("got %d %s", w.Code, w.Body)
		}
	}
	c := s.metrics.Drain().Counters
	if c[svc.MetricID("canary_requests_total", "box", "dep")] != 3 || c[svc.MetricID("errors_total", "box", "checkout", "code", "bad_release")] != 3 {
		t.Fatalf("counters: %v", c)
	}
}
