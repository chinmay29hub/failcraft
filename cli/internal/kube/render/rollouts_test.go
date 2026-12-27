package render

import (
	"testing"

	"k8s.io/apimachinery/pkg/apis/meta/v1/unstructured"

	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

func rolloutSvc(r stack.Rollout) stack.Service {
	return stack.Service{Name: "checkout", Box: "checkout", Kind: "checkout", Image: "i", Ports: []int{8080}, Replicas: 2,
		Kube: &stack.KubeWorkload{Rollout: r}}
}

func TestCanaryRollout(t *testing.T) {
	ms, err := Render(ns, "flashsale", []stack.Service{rolloutSvc(stack.Rollout{Kind: "canary", MaxSurgePct: 25, MaxUnavailablePct: 0,
		Steps: []stack.RolloutStep{{Kind: "set_weight", WeightPct: 20}, {Kind: "pause", PauseMS: 30000}, {Kind: "set_weight", WeightPct: 50}, {Kind: "pause", PauseMS: 30000}}})})
	if err != nil {
		t.Fatal(err)
	}
	for _, m := range ms {
		if m.Kind == "Deployment" {
			t.Fatal("a Deployment was rendered next to the Rollout")
		}
	}
	r := find[map[string]any](t, ms, "Rollout", "checkout")
	steps, _, _ := unstructured.NestedSlice(r, "spec", "strategy", "canary", "steps")
	want := []any{
		map[string]any{"setWeight": int64(20)}, map[string]any{"pause": map[string]any{"duration": "30s"}},
		map[string]any{"setWeight": int64(50)}, map[string]any{"pause": map[string]any{"duration": "30s"}},
	}
	if len(steps) != len(want) {
		t.Fatalf("steps = %v", steps)
	}
	for i := range want {
		if w, g := want[i].(map[string]any), steps[i].(map[string]any); len(g) != 1 || (w["setWeight"] != nil && g["setWeight"] != w["setWeight"]) {
			t.Fatalf("step %d = %v, want %v", i, g, w)
		}
	}
	if s, _, _ := unstructured.NestedString(r, "spec", "strategy", "canary", "maxSurge"); s != "25%" {
		t.Fatalf("maxSurge = %q", s)
	}
	if l, _, _ := unstructured.NestedString(r, "spec", "selector", "matchLabels", "app.kubernetes.io/name"); l != "checkout" {
		t.Fatalf("selector = %q", l)
	}
}

func TestBlueGreenRollout(t *testing.T) {
	promote := 45500
	ms, err := Render(ns, "flashsale", []stack.Service{rolloutSvc(stack.Rollout{Kind: "blue_green", AutoPromotionMS: &promote})})
	if err != nil {
		t.Fatal(err)
	}
	r := find[map[string]any](t, ms, "Rollout", "checkout")
	bg, _, _ := unstructured.NestedMap(r, "spec", "strategy", "blueGreen")
	if bg["activeService"] != "checkout" || bg["previewService"] != "checkout-preview" || bg["autoPromotionEnabled"] != true ||
		bg["autoPromotionSeconds"] != int64(46) || bg["scaleDownDelaySeconds"] != int64(30) {
		t.Fatalf("blueGreen = %v", bg)
	}
	find[any](t, ms, "Service", "checkout-preview")
	env, _, _ := unstructured.NestedSlice(r, "spec", "template", "spec", "containers")
	if env[0].(map[string]any)["env"] == nil {
		t.Fatal("the pod does not read the bad-release annotation")
	}
}

func TestBlueGreenWithoutAutoPromotionWaitsForManual(t *testing.T) {
	ms, err := Render(ns, "flashsale", []stack.Service{rolloutSvc(stack.Rollout{Kind: "blue_green"})})
	if err != nil {
		t.Fatal(err)
	}
	bg, _, _ := unstructured.NestedMap(find[map[string]any](t, ms, "Rollout", "checkout"), "spec", "strategy", "blueGreen")
	if bg["autoPromotionEnabled"] != false || bg["autoPromotionSeconds"] != nil {
		t.Fatalf("blueGreen = %v", bg)
	}
}

func TestCanaryPauseWithoutDurationAndBadSteps(t *testing.T) {
	ms, err := Render(ns, "flashsale", []stack.Service{rolloutSvc(stack.Rollout{Kind: "canary", Steps: []stack.RolloutStep{{Kind: "pause"}}})})
	if err != nil {
		t.Fatal(err)
	}
	steps, _, _ := unstructured.NestedSlice(find[map[string]any](t, ms, "Rollout", "checkout"), "spec", "strategy", "canary", "steps")
	if len(steps) != 1 || len(steps[0].(map[string]any)["pause"].(map[string]any)) != 0 {
		t.Fatalf("steps = %v", steps)
	}
	for _, bad := range []stack.Rollout{
		{Kind: "canary", Steps: []stack.RolloutStep{{Kind: "set_weight", WeightPct: 101}}},
		{Kind: "canary", Steps: []stack.RolloutStep{{Kind: "jump"}}},
		{Kind: "canary", ErrorRate: 1.5},
	} {
		if _, err := Render(ns, "flashsale", []stack.Service{rolloutSvc(bad)}); err == nil {
			t.Errorf("%+v rendered", bad)
		}
	}
}

func TestCNPGCluster(t *testing.T) {
	pg := stack.Service{Name: "pg", Box: "pg", Kind: "postgres", Image: "ghcr.io/x/pg:18@sha256:abc", CPUs: 2, Ports: []int{5432},
		CNPG: &stack.CNPG{Instances: 3, MaxConnections: 103, InitSQL: "CREATE ROLE failcraft;"}}
	ms, err := Render(ns, "flashsale", []stack.Service{pg})
	if err != nil {
		t.Fatal(err)
	}
	for _, m := range ms {
		if m.Kind == "StatefulSet" || m.Kind == "Deployment" {
			t.Fatalf("rendered a %s next to the Cluster", m.Kind)
		}
	}
	c := find[map[string]any](t, ms, "Cluster", "pg")
	if n, _, _ := unstructured.NestedInt64(c, "spec", "instances"); n != 3 {
		t.Fatalf("instances = %d", n)
	}
	if s, _, _ := unstructured.NestedString(c, "spec", "imageName"); s != pg.Image {
		t.Fatalf("imageName = %q", s)
	}
	if s, _, _ := unstructured.NestedString(c, "spec", "postgresql", "parameters", "max_connections"); s != "103" {
		t.Fatalf("max_connections = %q", s)
	}
	if s, _, _ := unstructured.NestedString(c, "spec", "resources", "limits", "cpu"); s != "2" {
		t.Fatalf("cpu = %q", s)
	}
	refs, _, _ := unstructured.NestedSlice(c, "spec", "bootstrap", "initdb", "postInitApplicationSQLRefs", "secretRefs")
	if len(refs) != 1 || refs[0].(map[string]any)["name"] != "pg-init" {
		t.Fatalf("secretRefs = %v", refs)
	}
	find[any](t, ms, "Secret", "pg-init")
	find[any](t, ms, "Secret", "pg-owner") // initdb.secret: CNPG gives the owner this password
	if n, _, _ := unstructured.NestedString(c, "spec", "bootstrap", "initdb", "secret", "name"); n != "pg-owner" {
		t.Fatalf("initdb secret = %q", n)
	}
}
