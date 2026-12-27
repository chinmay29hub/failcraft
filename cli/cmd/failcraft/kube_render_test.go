package main

import (
	"slices"
	"testing"

	corev1 "k8s.io/api/core/v1"

	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
	"github.com/chinmay29hub/failcraft/cli/internal/kube/render"
	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

func TestRenderKubeDesignCapacity(t *testing.T) {
	d, err := flashsale.ParseDesign([]byte(`{
		"boxes":[{"id":"capacity","kind":"cluster","nodes":2,"node_cpu_millis":1000,
			"node_memory_mib":2048,"node_autoscaler":{"kind":"none"}}],
		"links":[]
	}`))
	if err != nil {
		t.Fatal(err)
	}
	ms, err := renderKubeDesign("failcraft-capacity-test", "flashsale", d, []stack.Service{{Name: "checkout", Image: "test"}})
	if err != nil {
		t.Fatal(err)
	}
	for _, m := range ms {
		quota, ok := m.Obj.(*corev1.ResourceQuota)
		if !ok {
			continue
		}
		cpu, memory := quota.Spec.Hard[corev1.ResourceRequestsCPU], quota.Spec.Hard[corev1.ResourceRequestsMemory]
		if quota.Namespace != "failcraft-capacity-test" || cpu.MilliValue() != 2000 || memory.Value() != 4096<<20 {
			t.Fatalf("quota: %+v", quota)
		}
		return
	}
	t.Fatal("design did not produce a resource quota")
}

func TestRenderKubeDesignIncludesGateway(t *testing.T) {
	d, err := flashsale.ParseDesign([]byte(`{
		"boxes":[{"id":"gw","kind":"gateway","timeout_ms":1000,
			"retry":{"retries":0,"per_try_timeout_ms":0,"backoff":{"kind":"none"}}}],
		"links":[{"from":"gw","to":"checkout","role":"http"}]
	}`))
	if err != nil {
		t.Fatal(err)
	}
	ms, err := renderKubeDesign("failcraft-gateway-test", "flashsale", d, []stack.Service{{
		Name: "checkout", Image: "test", Ports: []int{8080},
	}})
	if err != nil {
		t.Fatal(err)
	}
	for _, kind := range []string{"GatewayClass", "EnvoyProxy", "Gateway", "HTTPRoute"} {
		if !slices.ContainsFunc(ms, func(m render.Manifest) bool { return m.Kind == kind }) {
			t.Errorf("missing %s", kind)
		}
	}
}

func TestRenderKubeDesignIncludesMesh(t *testing.T) {
	d, err := flashsale.ParseDesign([]byte(`{
		"boxes":[{"id":"mesh","kind":"service_mesh","retry":{"retries":2,"per_try_timeout_ms":500,"backoff":{"kind":"none"}},
			"retry_budget_pct":0,"outlier":{"enabled":false,"consecutive_5xx":0,"base_ejection_ms":0,"max_ejection_pct":0},
			"sidecar":{"max_concurrency":8,"max_pending":8,"cpu_request_millis":0,"cpu_limit_millis":0,"cpu_per_request":{"kind":"constant","ns":0}}}],
		"links":[]
	}`))
	if err != nil {
		t.Fatal(err)
	}
	ms, err := renderKubeDesign("failcraft-mesh-test", "flashsale", d, []stack.Service{
		{Name: "checkout", Kind: "checkout", Image: "test"}, {Name: "pg", Kind: "postgres", Image: "test"}})
	if err != nil {
		t.Fatal(err)
	}
	var rules []string
	for _, m := range ms {
		if m.Kind == "DestinationRule" || m.Kind == "VirtualService" {
			rules = append(rules, m.Kind+"/"+m.Name)
		}
	}
	if want := []string{"DestinationRule/checkout", "VirtualService/checkout"}; !slices.Equal(rules, want) {
		t.Fatalf("mesh objects %v, want %v", rules, want)
	}
}

func TestPrimarySelector(t *testing.T) {
	d, err := flashsale.ParseDesign([]byte(`{"boxes":[{"id":"pg","kind":"postgres","replication":{"kind":"async","replicas":1}},
		{"id":"solo","kind":"postgres"}],"links":[]}`))
	if err != nil {
		t.Fatal(err)
	}
	if got, want := pgSelector(d, "pg"), "cnpg.io/cluster=pg,cnpg.io/instanceRole=primary"; got != want {
		t.Fatalf("replicated: %q, want %q", got, want)
	}
	if got, want := pgSelector(d, "solo"), "app.kubernetes.io/name=solo"; got != want {
		t.Fatalf("single: %q, want %q", got, want)
	}
}
