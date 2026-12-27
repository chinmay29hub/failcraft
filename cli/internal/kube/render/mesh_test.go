package render

import (
	"encoding/json"
	"strings"
	"testing"

	"k8s.io/apimachinery/pkg/apis/meta/v1/unstructured"

	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
)

func meshSpec(t *testing.T) flashsale.MeshSpec {
	t.Helper()
	var m flashsale.MeshSpec
	raw := `{"retry":{"retries":2,"per_try_timeout_ms":500,"backoff":{"kind":"none"}},"retry_budget_pct":0,
	 "outlier":{"enabled":true,"consecutive_5xx":5,"base_ejection_ms":30000,"max_ejection_pct":10},
	 "sidecar":{"max_concurrency":64,"max_pending":32}}`
	if err := json.Unmarshal([]byte(raw), &m); err != nil {
		t.Fatal(err)
	}
	return m
}

func TestMeshObjects(t *testing.T) {
	ms, err := Mesh(ns, meshSpec(t), []string{"checkout", "payment"})
	if err != nil {
		t.Fatal(err)
	}
	gw := find[map[string]any](t, ms, "Gateway", "waypoint")
	if c, _, _ := unstructured.NestedString(gw, "spec", "gatewayClassName"); c != "istio-waypoint" {
		t.Fatalf("class = %q", c)
	}
	dr := find[map[string]any](t, ms, "DestinationRule", "checkout")
	if h, _, _ := unstructured.NestedString(dr, "spec", "host"); h != "checkout."+ns+".svc.cluster.local" {
		t.Fatalf("host = %q", h)
	}
	if n, _, _ := unstructured.NestedInt64(dr, "spec", "trafficPolicy", "connectionPool", "tcp", "maxConnections"); n != 64 {
		t.Fatalf("maxConnections = %d", n)
	}
	if n, _, _ := unstructured.NestedInt64(dr, "spec", "trafficPolicy", "outlierDetection", "consecutive5xxErrors"); n != 5 {
		t.Fatalf("consecutive5xxErrors = %d", n)
	}
	if s, _, _ := unstructured.NestedString(dr, "spec", "trafficPolicy", "outlierDetection", "baseEjectionTime"); s != "30000ms" {
		t.Fatalf("baseEjectionTime = %q", s)
	}
	vs := find[map[string]any](t, ms, "VirtualService", "payment")
	http, _, _ := unstructured.NestedSlice(vs, "spec", "http")
	r := http[0].(map[string]any)["retries"].(map[string]any)
	if r["attempts"] != int64(2) || r["perTryTimeout"] != "500ms" || r["retryOn"] != "5xx,reset,connect-failure" {
		t.Fatalf("retries: %v", r)
	}
}

func TestMeshNotesWhatIstioCannotDo(t *testing.T) {
	m := meshSpec(t)
	if n := MeshNotes(m); len(n) != 0 {
		t.Fatalf("notes: %v", n)
	}
	m.RetryBudgetPct = 20
	m.Retry.Backoff.Kind = "exponential"
	n := MeshNotes(m)
	if len(n) != 2 || !strings.Contains(n[0], "retry_budget_pct") || !strings.Contains(n[1], "exponential") {
		t.Fatalf("notes: %v", n)
	}
	if _, err := Mesh(ns, m, nil); err != nil {
		t.Fatal(err)
	}
}

func TestChaosObjects(t *testing.T) {
	var f flashsale.ChaosSpec
	f.ID = "c"
	f.Fault.Kind, f.Fault.DurationMS, f.Fault.Prob = "loss", 5000, 0.3
	m, err := Chaos(ns, "flashsale", "c", "pg", "", f)
	if err != nil {
		t.Fatal(err)
	}
	o := m.Obj.(map[string]any)
	if m.Kind != "NetworkChaos" {
		t.Fatalf("kind %s", m.Kind)
	}
	if l, _, _ := unstructured.NestedString(o, "spec", "loss", "loss"); l != "30" {
		t.Fatalf("loss = %q", l)
	}
	if d, _, _ := unstructured.NestedString(o, "spec", "duration"); d != "5000ms" {
		t.Fatalf("duration = %q", d)
	}
	f.Fault.Kind, f.Fault.Count = "pod_kill", 1
	if m, err = Chaos(ns, "flashsale", "c", "pg", "", f); err != nil || m.Kind != "PodChaos" {
		t.Fatalf("pod_kill: %v %s", err, m.Kind)
	}
	f.Fault.Kind = "partition"
	if _, err = Chaos(ns, "flashsale", "c", "pg", "", f); err == nil {
		t.Fatal("partition without peer accepted")
	}
	m, err = Chaos(ns, "flashsale", "c", "checkout", "pg", f)
	if err != nil {
		t.Fatal(err)
	}
	if d, _, _ := unstructured.NestedString(m.Obj.(map[string]any), "spec", "direction"); d != "both" {
		t.Fatalf("direction = %q", d)
	}
	f.Fault.Kind = "reset"
	if _, err = Chaos(ns, "flashsale", "c", "pg", "", f); err == nil {
		t.Fatal("reset accepted")
	}
}
