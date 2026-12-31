package preflight

import (
	"context"
	"strings"
	"testing"
	"time"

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
	if r := EvaluateCluster(ok, 2000, 0, true, true); r.Refused() {
		t.Fatalf("all present: %+v", r.Items)
	}
	noSC := ok
	noSC.DefaultStorageClass = ""
	r := EvaluateCluster(noSC, 0, 0, false, false)
	if it, _ := find(r, "storage class"); !r.Refused() || !strings.Contains(it.Hint, "standard") {
		t.Fatalf("no default SC: %+v", r.Items)
	}
	noMetrics := ok
	noMetrics.MetricsAPI = false
	if r := EvaluateCluster(noMetrics, 0, 0, true, false); !r.Refused() {
		t.Fatal("needMetrics without metrics must refuse")
	}
	if r := EvaluateCluster(noMetrics, 0, 0, false, false); r.Refused() {
		t.Fatal("metrics not needed must pass")
	}
	noGW := ok
	noGW.GatewayAPI = false
	if r := EvaluateCluster(noGW, 0, 0, false, true); !r.Refused() {
		t.Fatal("needGateway without the GatewayClass API must refuse")
	}
	small := ok
	small.AllocatableMiB = 1000
	if r := EvaluateCluster(small, 2000, 0, false, false); !r.Refused() {
		t.Fatal("1000 < 2000 must refuse")
	}
	busy := ok
	busy.AllocatableMilliCPU, busy.RequestedMilliCPU = 8000, 1350
	if r := EvaluateCluster(busy, 0, 6650, false, false); r.Refused() {
		t.Fatalf("6.65 of 6.65 free CPUs must fit: %+v", r.Items)
	}
	if r := EvaluateCluster(busy, 0, 7000, false, false); !r.Refused() || level(t, r, "node cpu") != Refuse {
		t.Fatalf("7 CPUs on 6.65 free must refuse: %+v", r.Items)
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

// Only nodes the design's pods can land on count, and only requests that stay after this up.
func TestGatherClusterCountsSchedulableCPU(t *testing.T) {
	worker := func(name string) *corev1.Node {
		return &corev1.Node{ObjectMeta: metav1.ObjectMeta{Name: name}, Status: corev1.NodeStatus{Allocatable: corev1.ResourceList{
			corev1.ResourceMemory: resource.MustParse("2Gi"), corev1.ResourceCPU: resource.MustParse("4"),
		}}}
	}
	cp := worker("cp")
	cp.Spec.Taints = []corev1.Taint{{Key: "node-role.kubernetes.io/control-plane", Effect: corev1.TaintEffectNoSchedule}}
	pod := func(ns, name, nodeName, cpu string, phase corev1.PodPhase, labels map[string]string) *corev1.Pod {
		return &corev1.Pod{
			ObjectMeta: metav1.ObjectMeta{Namespace: ns, Name: name, Labels: labels},
			Spec: corev1.PodSpec{NodeName: nodeName, Containers: []corev1.Container{{Name: "c", Resources: corev1.ResourceRequirements{
				Requests: corev1.ResourceList{corev1.ResourceCPU: resource.MustParse(cpu)},
			}}}},
			Status: corev1.PodStatus{Phase: phase},
		}
	}
	cs := fake.NewClientset(worker("w1"), worker("w2"), cp,
		pod("kube-system", "counted", "w1", "500m", corev1.PodRunning, nil),
		pod("kube-system", "on-control-plane", "cp", "300m", corev1.PodRunning, nil),
		pod("flashsale", "design", "w1", "2", corev1.PodRunning, nil),
		pod("envoy-gateway-system", "proxy", "w2", "100m", corev1.PodRunning, map[string]string{"gateway.envoyproxy.io/owning-gateway-namespace": "flashsale"}),
		pod("kube-system", "done", "w2", "1", corev1.PodSucceeded, nil),
	)
	got := GatherCluster(context.Background(), &kube.Cluster{Client: cs, Namespace: "flashsale"})
	if got.AllocatableMilliCPU != 8000 || got.RequestedMilliCPU != 500 || got.AllocatableMiB != 4096 {
		t.Fatalf("got %+v, want 8000m allocatable, 500m requested, 4096 MiB", got)
	}
}

func TestWaitMetricsAPI(t *testing.T) {
	cs := fake.NewClientset()
	if WaitMetricsAPI(context.Background(), &kube.Cluster{Client: cs}, 50*time.Millisecond) {
		t.Fatal("no metrics API, yet the wait succeeded")
	}
	cs.Resources = []*metav1.APIResourceList{{GroupVersion: "metrics.k8s.io/v1beta1"}}
	if !WaitMetricsAPI(context.Background(), &kube.Cluster{Client: cs}, time.Second) {
		t.Fatal("the metrics API is served, yet the wait failed")
	}
}

// Each pod is a container: the RAM estimate counts the pods an autoscaler starts, not one per service.
func TestKubeMemoryCountsEveryPod(t *testing.T) {
	one := EvaluateKube(kubeFacts("lean", nil), []stack.Service{{Name: "checkout", MemEstimateMiB: 100}}, imgs, nil)
	many := EvaluateKube(kubeFacts("lean", nil), []stack.Service{{Name: "checkout", MemEstimateMiB: 100, Replicas: 2,
		Kube: &stack.KubeWorkload{Autoscale: &stack.Autoscale{Kind: "hpa", Min: 5, Max: 9}}}}, imgs, nil)
	if many.MemMiB-one.MemMiB != 400 {
		t.Fatalf("5 pods of 100 MiB add %d MiB over one, want 400", many.MemMiB-one.MemMiB)
	}
}
