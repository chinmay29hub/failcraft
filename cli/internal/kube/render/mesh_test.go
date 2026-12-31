package render

import (
	"encoding/json"
	"strings"
	"testing"

	corev1 "k8s.io/api/core/v1"
	metav1 "k8s.io/apimachinery/pkg/apis/meta/v1"
	"k8s.io/apimachinery/pkg/apis/meta/v1/unstructured"

	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
	"github.com/chinmay29hub/failcraft/cli/internal/stack"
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
	m.DeploymentID = "dep"
	return m
}

// linked is a service on the deployment the mesh's sidecar is linked to.
var linked = &stack.KubeWorkload{DeploymentID: "dep"}

func TestMeshObjects(t *testing.T) {
	ms, err := Mesh(ns, meshSpec(t), []stack.Service{{Name: "checkout", Replicas: 1, Kube: linked}, {Name: "payment", Replicas: 1}})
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
	if _, ok, _ := unstructured.NestedMap(find[map[string]any](t, ms, "DestinationRule", "payment"), "spec", "trafficPolicy", "connectionPool"); ok {
		t.Fatal("payment is not on the sidecar's deployment, yet it got the sidecar limits")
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
	m.Retry.Retries, m.Outlier.Enabled = 0, false
	if n := MeshNotes(m, nil); len(n) != 0 {
		t.Fatalf("notes: %v", n)
	}
	m.RetryBudgetPct = 20
	m.Retry.Backoff.Kind = "exponential"
	n := MeshNotes(m, nil)
	if len(n) != 2 || !strings.Contains(n[0], "retry_budget_pct") || !strings.Contains(n[1], "exponential") {
		t.Fatalf("notes: %v", n)
	}
	if _, err := Mesh(ns, m, nil); err != nil {
		t.Fatal(err)
	}
	m.Sidecar.MaxPending, m.Sidecar.CPULimitMilli = 0, 1000
	n = MeshNotes(m, nil)
	if len(n) != 4 || !strings.Contains(n[2], "max_pending 0") || !strings.Contains(n[3], "no sidecars") {
		t.Fatalf("notes: %v", n)
	}
	m.Outlier.Enabled = true
	hpa := &stack.KubeWorkload{DeploymentID: "dep", Autoscale: &stack.Autoscale{Min: 4, Max: 20}}
	n = MeshNotes(m, []stack.Service{{Name: "checkout", Kube: hpa}, {Name: "payment"}})
	// The simulation, like Envoy, neither retries nor ejects on a sidecar overflow, so no note for it.
	if len(n) != 5 || !strings.Contains(n[4], "4 starting pods") {
		t.Fatalf("notes: %v", n)
	}
}

// The waypoint enforces connectionPool limits per host, so per-pod sidecar limits scale with the pods,
// and max_pending 0 must not fall back to Istio's unlimited queue (preset 13 queued for seconds).
func TestMeshLimitsPerPod(t *testing.T) {
	m := meshSpec(t)
	m.Sidecar.MaxConcurrency, m.Sidecar.MaxPending = 1, 0
	hpa := &stack.KubeWorkload{DeploymentID: "dep", Autoscale: &stack.Autoscale{Min: 4, Max: 20}}
	ms, err := Mesh(ns, m, []stack.Service{{Name: "checkout", Replicas: 2, Kube: hpa}})
	if err != nil {
		t.Fatal(err)
	}
	dr := find[map[string]any](t, ms, "DestinationRule", "checkout")
	pool, _, _ := unstructured.NestedMap(dr, "spec", "trafficPolicy", "connectionPool")
	if c, _, _ := unstructured.NestedInt64(pool, "tcp", "maxConnections"); c != 4 {
		t.Fatalf("maxConnections = %d", c)
	}
	if p, _, _ := unstructured.NestedInt64(pool, "http", "http1MaxPendingRequests"); p != 1 {
		t.Fatalf("http1MaxPendingRequests = %d", p)
	}
	m.Sidecar.MaxConcurrency, m.Sidecar.MaxPending = 64, 64
	ms, _ = Mesh(ns, m, []stack.Service{{Name: "checkout", Replicas: 4, Kube: linked}})
	dr = find[map[string]any](t, ms, "DestinationRule", "checkout")
	if p, _, _ := unstructured.NestedInt64(dr, "spec", "trafficPolicy", "connectionPool", "http", "http1MaxPendingRequests"); p != 256 {
		t.Fatalf("http1MaxPendingRequests = %d", p)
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

func TestOffWaypointKeepsOnlyMeshHostsOnTheWaypoint(t *testing.T) {
	svc := func(name string) Manifest {
		return Manifest{APIVersion: "v1", Kind: "Service", Name: name, Obj: &corev1.Service{ObjectMeta: metav1.ObjectMeta{Name: name}}}
	}
	ms := []Manifest{svc("checkout"), svc("checkout-pods"), svc("pg"), svc("fc-toxiproxy"), svc("lb")}
	OffWaypoint(ms, []stack.Service{{Name: "checkout"}})
	for _, m := range ms {
		got := m.Obj.(*corev1.Service).Labels["istio.io/use-waypoint"]
		want := "none"
		if m.Name == "checkout" || m.Name == "checkout-pods" {
			want = ""
		}
		if got != want {
			t.Errorf("%s: use-waypoint = %q, want %q", m.Name, got, want)
		}
	}
}
