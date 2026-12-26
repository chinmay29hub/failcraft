package flashsale

import (
	"encoding/json"
	"os"
	"slices"
	"testing"
)

func TestTechOfDefaults(t *testing.T) {
	for _, tc := range []struct{ box, want string }{
		{`{"id":"lb","kind":"load_balancer"}`, "nginx"},
		{`{"id":"lb","kind":"load_balancer","tech":"haproxy"}`, "haproxy"},
		{`{"id":"pg","kind":"postgres"}`, ""},
		{`{"id":"my","kind":"mysql"}`, ""},
		{`{"id":"d","kind":"distributed_sql","flavor":{"kind":"tidb"}}`, "tidb"},
		{`{"id":"d","kind":"distributed_sql","flavor":{"kind":"yugabyte"}}`, "yugabyte"},
		{`{"id":"p","kind":"connection_pooler","flavor":"proxysql"}`, "proxysql"},
		{`{"id":"q","kind":"queue_stream","tech":"default","broker":{"kind":"rabbitmq"}}`, "rabbitmq"},
		{`{"id":"c","kind":"cdn"}`, "varnish"},
	} {
		if got := techOf(Box{ID: "x", Kind: kindOf(t, tc.box), Raw: json.RawMessage(tc.box)}); got != tc.want {
			t.Errorf("techOf(%s) = %q, want %q", tc.box, got, tc.want)
		}
	}
}

func kindOf(t *testing.T, raw string) string {
	t.Helper()
	var h struct{ Kind string }
	if err := json.Unmarshal([]byte(raw), &h); err != nil {
		t.Fatal(err)
	}
	return h.Kind
}

func TestUnsupportedNamesKindAndTech(t *testing.T) {
	d := Design{Boxes: []Box{{ID: "lb", Kind: "load_balancer", Raw: json.RawMessage(`{"id":"lb","kind":"load_balancer","tech":"bogus","algorithm":"round_robin"}`)}}}
	want := "box lb: load_balancer tech bogus has no real-mode implementation yet (simulation only)"
	if got := d.Unsupported(); !slices.Contains(got, want) {
		t.Fatalf("Unsupported() = %q, want %q", got, want)
	}
}

func TestCatalogueGate(t *testing.T) {
	raw, err := os.ReadFile("../../../testdata/flashsale/catalogue.json")
	if err != nil {
		t.Fatal(err)
	}
	var m struct {
		Entries []struct {
			Kind, Tech string
			Real       struct{ Docker, K8s *string }
		}
	}
	if err := json.Unmarshal(raw, &m); err != nil {
		t.Fatal(err)
	}
	support := RealSupport()
	inManifest := map[KindTech]bool{}
	k8s := map[KindTech]*string{}
	for _, e := range m.Entries {
		k := KindTech{e.Kind, e.Tech}
		inManifest[k] = true
		k8s[k] = e.Real.K8s
		// a P9 technology runs on Kubernetes only when kubeP9 lists it; the rest are Docker only
		// (the Traefik Gateway is a Kubernetes-only manifest renderer, not a registered box technology)
		if e.Real.K8s != nil && *e.Real.K8s == "P9" && !slices.Contains(kubeP9, k) && e.Kind != "gateway" {
			t.Errorf("manifest says %s/%s runs on Kubernetes in P9, but kubeP9 lacks it", e.Kind, e.Tech)
		}
		if d := e.Real.Docker; d != nil && !slices.Contains(support, k) {
			t.Errorf("manifest says %s/%s runs on Docker in %s, but RealSupport() lacks it", e.Kind, e.Tech, *d)
		}
	}
	for _, k := range kubeP9 {
		if v := k8s[k]; v == nil {
			t.Errorf("kubeP9 has %s/%s, but the manifest gives it no Kubernetes phase", k.Kind, k.Tech)
		}
	}
	for _, k := range support {
		if !inManifest[k] {
			t.Errorf("RealSupport() has %s/%s, which is not a manifest entry", k.Kind, k.Tech)
		}
	}
}

func TestStorePortPerTech(t *testing.T) {
	for _, tc := range []struct {
		kind, tech string
		want       int
	}{
		{"postgres", "", 5432}, {"mysql", "", 3306}, {"distributed_sql", "tidb", 4000}, {"distributed_sql", "yugabyte", 5433},
		{"distributed_sql", "cockroachdb", 26258}, {"postgres", "patroni", 5000}, {"connection_pooler", "proxysql", 6033},
		{"cache_kv", "valkey", 6379}, {"queue_stream", "rabbitmq", 5672},
	} {
		if got := storePort(tc.kind, tc.tech); got != tc.want {
			t.Errorf("storePort(%s, %s) = %d, want %d", tc.kind, tc.tech, got, tc.want)
		}
	}
}

func TestRegisterPanicsOnDuplicate(t *testing.T) {
	k := KindTech{"test_kind", "dup"}
	register(k, nil)
	defer delete(renderers, k)
	defer func() {
		if recover() == nil {
			t.Fatal("a duplicate register did not panic")
		}
	}()
	register(k, nil)
}

// TestKubeP9IsAllowlisted pins which P9 technology runs on Kubernetes; every other registered one is refused.
func TestKubeP9IsAllowlisted(t *testing.T) {
	for k := range renderers {
		b := Box{ID: "x", Kind: k.Kind, Raw: json.RawMessage(`{"tech":"` + k.Tech + `"}`)}
		if k.Tech == "" {
			b.Raw = json.RawMessage(`{}`)
		}
		if want := !slices.Contains(kubeP9, k); kubeDockerOnly(b) != want {
			t.Errorf("%s/%s: kubeDockerOnly = %v, want %v", k.Kind, k.Tech, !want, want)
		}
	}
	b := Box{ID: "r", Kind: "outbox_relay", Raw: json.RawMessage(`{"mode":{"kind":"cdc"}}`)}
	if !kubeDockerOnly(b) {
		t.Error("CDC relay must be Docker only on Kubernetes")
	}
}
