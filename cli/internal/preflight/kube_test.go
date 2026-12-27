package preflight

import (
	"context"
	"strings"
	"testing"

	"errors"

	"github.com/chinmay29hub/failcraft/cli/internal/kube"
	"github.com/chinmay29hub/failcraft/cli/internal/stack"
	corev1 "k8s.io/api/core/v1"
	storagev1 "k8s.io/api/storage/v1"
	"k8s.io/apimachinery/pkg/api/resource"
	metav1 "k8s.io/apimachinery/pkg/apis/meta/v1"
	metav1un "k8s.io/apimachinery/pkg/apis/meta/v1/unstructured"
	"k8s.io/apimachinery/pkg/runtime"
	"k8s.io/apimachinery/pkg/runtime/schema"
	dynfake "k8s.io/client-go/dynamic/fake"
	"k8s.io/client-go/kubernetes/fake"
)

func kubeFacts(profile string, svcs []stack.Service) KubeFacts {
	return KubeFacts{Docker: okFacts(svcs), CgroupVersion: "2", Profile: profile}
}

func TestKubeRefusesMeshOnLean(t *testing.T) {
	f := kubeFacts("lean", nil)
	f.Mesh = true
	r := EvaluateKube(f, nil, imgs, nil)
	it, ok := find(r, "mesh")
	if !ok || it.Level != Refuse || !strings.Contains(it.Detail, "--profile full") {
		t.Fatalf("lean: got %+v ok=%v", it, ok)
	}
	f.Profile = "full"
	if r := EvaluateKube(f, nil, imgs, nil); r.Refused() {
		t.Fatalf("full must not be refused: %+v", r.Items)
	}
}

func TestKubeCountsAddonsAndNodes(t *testing.T) {
	svcs := []stack.Service{svc("a", "web:1@sha256:bb", false, 500, 1)}
	addons := map[string]int{"metrics-server": 64, "envoy-gateway": 256}
	f := kubeFacts("lean", svcs)
	f.Docker.Present["web:1@sha256:bb"] = true
	r := EvaluateKube(f, svcs, imgs, addons)
	if r.MemMiB != 1520 {
		t.Fatalf("MemMiB = %d, want 1520", r.MemMiB)
	}
	need := (int64(r.MemMiB) + HeadroomMiB) << 20
	f.Docker.Info.MemTotal = need - 1<<20
	if r := EvaluateKube(f, svcs, imgs, addons); !r.Refused() {
		t.Fatalf("want refused: %+v", r.Items)
	}
	f.Docker.Info.MemTotal = need * 13 / 10
	if r := EvaluateKube(f, svcs, imgs, addons); r.Refused() {
		t.Fatalf("30%% more memory must pass: %+v", r.Items)
	}
}

func TestKubeSkipsCompose(t *testing.T) {
	f := kubeFacts("lean", nil)
	f.Docker.Compose, f.Docker.ComposeErr = "", errors.New("unknown command")
	r := EvaluateKube(f, nil, imgs, nil)
	if _, ok := find(r, "compose"); ok || r.Refused() {
		t.Fatalf("got %+v", r.Items)
	}
}

func TestKubeWarnsCgroupV1(t *testing.T) {
	f := kubeFacts("lean", nil)
	f.CgroupVersion = "1"
	r := EvaluateKube(f, nil, imgs, nil)
	if level(t, r, "cgroup") != Warn || r.Refused() {
		t.Fatalf("got %+v", r.Items)
	}
}

func TestClusterChecks(t *testing.T) {
	ok := ClusterFacts{MetricsAPI: true, DefaultStorageClass: "standard", AllocatableMiB: 4096, GatewayAPI: true}
	if r := EvaluateCluster(ok, 2000, true, true); r.Refused() {
		t.Fatalf("all present: %+v", r.Items)
	}
	noSC := ok
	noSC.DefaultStorageClass = ""
	r := EvaluateCluster(noSC, 0, false, false)
	if it, _ := find(r, "storage class"); !r.Refused() || !strings.Contains(it.Hint, "standard") {
		t.Fatalf("no default SC: %+v", r.Items)
	}
	noMetrics := ok
	noMetrics.MetricsAPI = false
	if r := EvaluateCluster(noMetrics, 0, true, false); !r.Refused() {
		t.Fatal("needMetrics without metrics must refuse")
	}
	if r := EvaluateCluster(noMetrics, 0, false, false); r.Refused() {
		t.Fatal("metrics not needed must pass")
	}
	noGW := ok
	noGW.GatewayAPI = false
	if r := EvaluateCluster(noGW, 0, false, true); !r.Refused() {
		t.Fatal("needGateway without the GatewayClass API must refuse")
	}
	small := ok
	small.AllocatableMiB = 1000
	if r := EvaluateCluster(small, 2000, false, false); !r.Refused() {
		t.Fatal("1000 < 2000 must refuse")
	}
}

func node(name, mem string) *corev1.Node {
	return &corev1.Node{
		ObjectMeta: metav1.ObjectMeta{Name: name},
		Status:     corev1.NodeStatus{Allocatable: corev1.ResourceList{corev1.ResourceMemory: resource.MustParse(mem)}},
	}
}

func TestGatherCluster(t *testing.T) {
	sc := &storagev1.StorageClass{ObjectMeta: metav1.ObjectMeta{
		Name: "standard", Annotations: map[string]string{"storageclass.kubernetes.io/is-default-class": "true"},
	}}
	other := &storagev1.StorageClass{ObjectMeta: metav1.ObjectMeta{Name: "fast"}}
	cs := fake.NewClientset(sc, other, node("n1", "2Gi"), node("n2", "2Gi"))
	cs.Resources = []*metav1.APIResourceList{{GroupVersion: "metrics.k8s.io/v1beta1"}}
	gvr := schema.GroupVersionResource{Group: "gateway.networking.k8s.io", Version: "v1", Resource: "gatewayclasses"}
	gc := &metav1un.Unstructured{Object: map[string]any{
		"apiVersion": "gateway.networking.k8s.io/v1", "kind": "GatewayClass", "metadata": map[string]any{"name": "eg"},
	}}
	dyn := dynfake.NewSimpleDynamicClientWithCustomListKinds(runtime.NewScheme(),
		map[schema.GroupVersionResource]string{gvr: "GatewayClassList"}, gc)

	got := GatherCluster(context.Background(), &kube.Cluster{Client: cs, Dynamic: dyn})
	want := ClusterFacts{MetricsAPI: true, DefaultStorageClass: "standard", AllocatableMiB: 4096, GatewayAPI: true}
	if got != want {
		t.Fatalf("got %+v, want %+v", got, want)
	}

	empty := GatherCluster(context.Background(), &kube.Cluster{Client: fake.NewClientset(), Dynamic: dynfake.NewSimpleDynamicClientWithCustomListKinds(runtime.NewScheme(), map[schema.GroupVersionResource]string{gvr: "GatewayClassList"})})
	if empty != (ClusterFacts{GatewayAPI: true}) {
		t.Fatalf("empty cluster: %+v", empty)
	}
}
