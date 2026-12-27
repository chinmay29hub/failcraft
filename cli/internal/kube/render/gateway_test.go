package render

import (
	"encoding/json"
	"slices"
	"testing"

	corev1 "k8s.io/api/core/v1"
	"k8s.io/apimachinery/pkg/apis/meta/v1/unstructured"
	"k8s.io/apimachinery/pkg/util/strategicpatch"

	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
	"github.com/chinmay29hub/failcraft/cli/internal/kube/kind"
)

func TestGatewayManifestsAndEnvoyNodePortPatch(t *testing.T) {
	g := flashsale.GatewaySpec{ID: "gw", Backend: "checkout", TimeoutMS: 2000}
	g.Retry.Retries, g.Retry.PerTryTimeoutMS = 2, 500
	g.Retry.Backoff.Kind, g.Retry.Backoff.MS = "fixed", 100
	ms, err := Gateway(ns, g)
	if err != nil {
		t.Fatal(err)
	}
	class := find[map[string]any](t, ms, "GatewayClass", ns)
	if name, _, _ := unstructured.NestedString(class, "spec", "controllerName"); name != "gateway.envoyproxy.io/gatewayclass-controller" {
		t.Fatalf("class controller = %q", name)
	}
	if ref, _, _ := unstructured.NestedString(class, "spec", "parametersRef", "namespace"); ref != ns {
		t.Fatalf("EnvoyProxy reference namespace = %q", ref)
	}
	if _, exists, _ := unstructured.NestedString(class, "metadata", "namespace"); exists {
		t.Fatal("a GatewayClass must be cluster-scoped")
	}
	proxy := find[map[string]any](t, ms, "EnvoyProxy", "failcraft")
	service, _, err := unstructured.NestedMap(proxy, "spec", "provider", "kubernetes", "envoyService")
	if err != nil || service["type"] != "NodePort" || service["externalTrafficPolicy"] != "Cluster" {
		t.Fatalf("Envoy Service: %v (%v)", service, err)
	}
	patch, _, err := unstructured.NestedMap(service, "patch", "value")
	if err != nil {
		t.Fatal(err)
	}
	original := []byte(`{"spec":{"ports":[{"name":"http-8080","port":8080,"targetPort":10080}]}}`)
	p, err := json.Marshal(patch)
	if err != nil {
		t.Fatal(err)
	}
	merged, err := strategicpatch.StrategicMergePatch(original, p, &corev1.Service{})
	if err != nil {
		t.Fatal(err)
	}
	var s corev1.Service
	if err := json.Unmarshal(merged, &s); err != nil {
		t.Fatal(err)
	}
	if len(s.Spec.Ports) != 1 || s.Spec.Ports[0].NodePort != kind.EntryNodePort || s.Spec.Ports[0].TargetPort.IntValue() != 10080 {
		t.Fatalf("patched Service ports: %+v", s.Spec.Ports)
	}
	ctp := find[map[string]any](t, ms, "ClientTrafficPolicy", "gw")
	if id, _, _ := unstructured.NestedString(ctp, "spec", "headers", "requestID"); id != "PreserveOrGenerate" {
		t.Fatalf("Envoy would replace the buyer's X-Request-Id: requestID = %q", id)
	}
	route := find[map[string]any](t, ms, "HTTPRoute", "gw")
	rules, _, _ := unstructured.NestedSlice(route, "spec", "rules")
	r := rules[0].(map[string]any)
	refs, _, _ := unstructured.NestedSlice(r, "backendRefs")
	backend := refs[0].(map[string]any)
	if backend["name"] != "checkout" || backend["port"] != int64(8080) {
		t.Fatalf("route backend: %v", backend)
	}
	timeouts, _, _ := unstructured.NestedMap(r, "timeouts")
	if timeouts["request"] != "2000ms" || timeouts["backendRequest"] != "500ms" {
		t.Fatalf("route timeouts: %v", timeouts)
	}
	retry, _, _ := unstructured.NestedMap(r, "retry")
	if retry["attempts"] != int64(2) || retry["backoff"] != "100ms" || !slices.Equal(retry["codes"].([]any), []any{int64(503)}) {
		t.Fatalf("route retry: %v", retry)
	}
}

func TestGatewayIsTheOnlyEntry(t *testing.T) {
	d := preset(t, "1")
	d["boxes"] = append(d["boxes"].([]any), map[string]any{"id": "gw", "kind": "gateway", "timeout_ms": 3000,
		"retry": map[string]any{"retries": 0, "per_try_timeout_ms": 0, "backoff": map[string]any{"kind": "none"}}})
	links := d["links"].([]any)
	for _, link := range links {
		l := link.(map[string]any)
		if l["from"] == "buyers" {
			l["to"] = "gw"
		}
	}
	d["links"] = append(links, map[string]any{"from": "gw", "to": "lb", "role": "http"})
	ms := mustRender(t, d)
	if s := find[*corev1.Service](t, ms, "Service", "lb"); s.Spec.Type != corev1.ServiceTypeClusterIP {
		t.Fatalf("backend load balancer Service type = %s", s.Spec.Type)
	}
	for _, m := range ms {
		if m.Name == "gw" {
			t.Fatalf("gateway rendered a workload: %v", m.Kind)
		}
	}
}
