package checkout

import (
	"net/http"
	"net/http/httptest"
	"testing"

	"github.com/chinmay29hub/failcraft/services/internal/svc"
)

func TestProductCountsOriginRequestsPerVia(t *testing.T) {
	s := &Server{metrics: svc.NewMetrics(), cfg: Config{BoxID: "checkout"}}
	for _, via := range []string{"cdn", "cdn", ""} {
		r := httptest.NewRequest(http.MethodGet, "/product/s1", nil)
		if via != "" {
			r.Header.Set("X-Failcraft-Via", via)
		}
		s.product(httptest.NewRecorder(), r)
	}
	c := s.metrics.Drain().Counters
	if c[svc.MetricID("origin_requests_total", "box", "cdn")] != 2 || c[svc.MetricID("origin_requests_total", "box", "checkout")] != 1 {
		t.Fatalf("counters = %v", c)
	}
}

func TestDrainReportsBackendInflight(t *testing.T) {
	s := &Server{metrics: svc.NewMetrics(), cfg: Config{BoxID: "checkout", Replica: 2, LB: "lb"}}
	s.inflight.Store(3)
	s.Handler().ServeHTTP(httptest.NewRecorder(), httptest.NewRequest(http.MethodPost, "/admin/metrics/drain", nil))
	g := s.metrics.Drain().Gauges
	if got := g[svc.MetricID("backend_inflight", "backend", "checkout-2", "box", "lb")]; got != 3 {
		t.Fatalf("gauges = %v", g)
	}
}
