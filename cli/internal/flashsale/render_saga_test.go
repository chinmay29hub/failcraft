package flashsale

import (
	"encoding/json"
	"strings"
	"testing"
)

// sagaDesign is preset 4 with the checkout paying through an order saga instead of calling the provider.
func sagaDesign(t *testing.T) json.RawMessage {
	t.Helper()
	var d struct {
		Boxes []map[string]any `json:"boxes"`
		Links []map[string]any `json:"links"`
	}
	if err := json.Unmarshal(presetRaw(t, 4), &d); err != nil {
		t.Fatal(err)
	}
	d.Boxes = append(d.Boxes, map[string]any{"id": "saga", "kind": "order_saga",
		"retry": map[string]any{"max_attempts": 3, "backoff": map[string]any{"kind": "exponential", "base_ms": 50, "cap_ms": 500}}})
	links := d.Links[:0]
	for _, l := range d.Links {
		if l["role"] == "payment_provider" {
			links = append(links, map[string]any{"from": "checkout", "to": "saga", "role": "saga"},
				map[string]any{"from": "saga", "to": l["to"], "role": "payment_provider"})
			continue
		}
		links = append(links, l)
	}
	d.Links = links
	raw, err := json.Marshal(d)
	if err != nil {
		t.Fatal(err)
	}
	return raw
}

func TestRenderOrderSaga(t *testing.T) {
	svcs := servicesOf(t, sagaDesign(t))
	temporal, saga := byName(t, svcs, "saga-temporal"), byName(t, svcs, "saga")
	if temporal.Kind != "temporal" || !strings.Contains(temporal.Image, "temporalio/temporal") || !strings.Contains(temporal.Image, "@sha256:") {
		t.Errorf("temporal service %+v", temporal)
	}
	if saga.Command[0] != "/saga" || saga.DependsOn["saga-temporal"] != healthy {
		t.Errorf("saga service %+v", saga)
	}
	var cfg struct {
		Slots   int
		Retry   struct{ Backoff struct{ Kind string } }
		Payment struct {
			URL       string
			TimeoutMS uint32 `json:"timeout_ms"`
		}
	}
	if err := json.Unmarshal([]byte(saga.Env["FAILCRAFT_CONFIG"]), &cfg); err != nil {
		t.Fatal(err)
	}
	if cfg.Retry.Backoff.Kind != "exponential" || cfg.Slots < 1 || !strings.HasPrefix(cfg.Payment.URL, "http://"+toxiproxyName+":") || cfg.Payment.TimeoutMS == 0 {
		t.Errorf("saga config %+v", cfg)
	}
	co := byName(t, svcs, "checkout-1")
	var cc struct {
		Payment *struct{ URL string }
		Saga    struct{ BoxID, Address, Namespace, Callback string } `json:"saga"`
	}
	if err := json.Unmarshal([]byte(co.Env["FAILCRAFT_CONFIG"]), &cc); err != nil {
		t.Fatal(err)
	}
	if cc.Payment == nil || cc.Saga.Address != "saga-temporal:7233" || cc.Saga.Namespace != "failcraft" || cc.Saga.Callback != "http://checkout-1:8080" {
		t.Errorf("checkout config %+v", cc)
	}
	if co.DependsOn["saga"] != healthy || co.DependsOn["saga-temporal"] != healthy {
		t.Errorf("checkout depends on %v", co.DependsOn)
	}
}

func TestOrderSagaIsDockerOnly(t *testing.T) {
	d := mustDesign(t, sagaDesign(t))
	if got := d.Unsupported(); len(got) != 0 {
		t.Errorf("docker: %v", got)
	}
	found := false
	for _, u := range d.UnsupportedFor("k8s") {
		found = found || strings.Contains(u, "saga") && strings.Contains(u, "Docker")
	}
	if !found {
		t.Errorf("k8s should refuse order_saga as Docker only: %v", d.UnsupportedFor("k8s"))
	}
}
