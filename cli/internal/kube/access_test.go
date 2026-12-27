package kube

import (
	"context"
	"reflect"
	"strings"
	"testing"
	"time"

	appsv1 "k8s.io/api/apps/v1"
	corev1 "k8s.io/api/core/v1"
	metav1 "k8s.io/apimachinery/pkg/apis/meta/v1"
	"k8s.io/apimachinery/pkg/apis/meta/v1/unstructured"
	"k8s.io/apimachinery/pkg/runtime"
	"k8s.io/apimachinery/pkg/runtime/schema"
	dynfake "k8s.io/client-go/dynamic/fake"
	"k8s.io/client-go/kubernetes/fake"
)

const testNS = "failcraft-flashsale"

func pod(name, app string, phase corev1.PodPhase, ready bool, deleting bool) *corev1.Pod {
	status := corev1.ConditionFalse
	if ready {
		status = corev1.ConditionTrue
	}
	p := &corev1.Pod{
		ObjectMeta: metav1.ObjectMeta{Name: name, Namespace: testNS, Labels: map[string]string{"app": app}},
		Status: corev1.PodStatus{
			Phase:      phase,
			Conditions: []corev1.PodCondition{{Type: corev1.PodReady, Status: status}},
		},
	}
	if deleting {
		now := metav1.Now()
		p.DeletionTimestamp = &now
		p.Finalizers = []string{"test"}
	}
	return p
}

func deployment(name string, replicas, ready int32) *appsv1.Deployment {
	return &appsv1.Deployment{
		ObjectMeta: metav1.ObjectMeta{Name: name, Namespace: testNS, Generation: 1},
		Spec:       appsv1.DeploymentSpec{Replicas: &replicas},
		Status:     appsv1.DeploymentStatus{ObservedGeneration: 1, ReadyReplicas: ready},
	}
}

func statefulSet(name string, replicas, ready int32) *appsv1.StatefulSet {
	return &appsv1.StatefulSet{
		ObjectMeta: metav1.ObjectMeta{Name: name, Namespace: testNS, Generation: 1},
		Spec:       appsv1.StatefulSetSpec{Replicas: &replicas},
		Status:     appsv1.StatefulSetStatus{ObservedGeneration: 1, ReadyReplicas: ready},
	}
}

func fakeCluster(objs ...runtime.Object) (*Cluster, *fake.Clientset) {
	cs := fake.NewClientset(objs...)
	return &Cluster{Name: testCluster, Namespace: testNS, Client: cs}, cs
}

func TestReadyPods(t *testing.T) {
	c, _ := fakeCluster(
		pod("a", "checkout", corev1.PodRunning, true, false),
		pod("b", "checkout", corev1.PodRunning, false, false),
		pod("c", "checkout", corev1.PodRunning, true, true),
		pod("d", "nginx", corev1.PodRunning, true, false),
		pod("e", "checkout", corev1.PodPending, true, false),
		pod("a0", "checkout", corev1.PodRunning, true, false),
	)
	got, err := c.ReadyPods(context.Background(), "app=checkout")
	if err != nil {
		t.Fatal(err)
	}
	if want := []string{"a", "a0"}; !reflect.DeepEqual(got, want) {
		t.Fatalf("ReadyPods = %v, want %v", got, want)
	}
}

func TestWaitReady(t *testing.T) {
	c, cs := fakeCluster(deployment("checkout", 2, 1), statefulSet("pg", 1, 1))
	go func() {
		time.Sleep(1500 * time.Millisecond)
		d := deployment("checkout", 2, 2)
		_, _ = cs.AppsV1().Deployments(testNS).UpdateStatus(context.Background(), d, metav1.UpdateOptions{})
	}()
	start := time.Now()
	var progress strings.Builder
	if err := c.WaitReady(context.Background(), 5*time.Second, &progress); err != nil {
		t.Fatal(err)
	}
	if d := time.Since(start); d < time.Second || d > 5*time.Second {
		t.Fatalf("WaitReady took %v", d)
	}
	if !strings.Contains(progress.String(), "deployment/checkout 1/2") {
		t.Fatalf("progress = %q, want the pending workload", progress.String())
	}

	c, _ = fakeCluster(deployment("checkout", 2, 1), statefulSet("pg", 1, 0))
	err := c.WaitReady(context.Background(), time.Second, nil)
	if err == nil {
		t.Fatal("WaitReady on 1/2 = nil, want timeout")
	}
	if want := "not ready after 1s: deployment/checkout 1/2, statefulset/pg 0/1"; err.Error() != want {
		t.Fatalf("err = %q, want %q", err, want)
	}

	// A rollout in progress (observedGeneration behind) is not ready even with all replicas ready.
	stale := deployment("checkout", 1, 1)
	stale.Generation = 2
	c, _ = fakeCluster(stale)
	if err := c.WaitReady(context.Background(), time.Second, nil); err == nil {
		t.Fatal("stale generation counted as ready")
	}

	// spec.replicas nil counts as 1.
	nilReplicas := deployment("checkout", 1, 1)
	nilReplicas.Spec.Replicas = nil
	c, _ = fakeCluster(nilReplicas)
	if err := c.WaitReady(context.Background(), time.Second, nil); err != nil {
		t.Fatalf("nil replicas with 1 ready: %v", err)
	}
}

func TestWaitReadyNamed(t *testing.T) {
	c, _ := fakeCluster(statefulSet("pg", 1, 1), deployment("checkout", 3, 0))
	if err := c.WaitReady(context.Background(), 2*time.Second, nil, "pg"); err != nil {
		t.Fatal(err)
	}
	err := c.WaitReady(context.Background(), time.Second, nil, "pg", "missing")
	if err == nil || !strings.Contains(err.Error(), "missing") {
		t.Fatalf("err = %v, want the missing workload named", err)
	}
}

func TestProxyURLs(t *testing.T) {
	c := &Cluster{Namespace: testNS, APIBase: "https://127.0.0.1:6443"}
	if got, want := c.PodProxyURL("checkout-abc", 8080),
		"https://127.0.0.1:6443/api/v1/namespaces/failcraft-flashsale/pods/checkout-abc:8080/proxy"; got != want {
		t.Fatalf("PodProxyURL = %q, want %q", got, want)
	}
	if got, want := c.ServiceProxyURL("fc-checkout", 8080),
		"https://127.0.0.1:6443/api/v1/namespaces/failcraft-flashsale/services/fc-checkout:8080/proxy"; got != want {
		t.Fatalf("ServiceProxyURL = %q, want %q", got, want)
	}
}

func fakeRollout(name string, replicas, ready int64) *unstructured.Unstructured {
	return &unstructured.Unstructured{Object: map[string]any{
		"apiVersion": "argoproj.io/v1alpha1", "kind": "Rollout",
		"metadata": map[string]any{"name": name, "namespace": testNS},
		"spec":     map[string]any{"replicas": replicas},
		"status":   map[string]any{"readyReplicas": ready},
	}}
}

func withRollouts(c *Cluster, objs ...*unstructured.Unstructured) {
	var rs []runtime.Object
	for _, o := range objs {
		rs = append(rs, o)
	}
	c.Dynamic = dynfake.NewSimpleDynamicClientWithCustomListKinds(runtime.NewScheme(),
		map[schema.GroupVersionResource]string{rolloutGVR: "RolloutList", cnpgGVR: "ClusterList"}, rs...)
}

func TestRedeployPatchesTemplate(t *testing.T) {
	c, cs := fakeCluster(deployment("pg", 1, 1))
	withRollouts(c, fakeRollout("checkout", 2, 2))
	ctx := context.Background()
	if err := c.Redeploy(ctx, "pg"); err != nil {
		t.Fatal(err)
	}
	d, _ := cs.AppsV1().Deployments(testNS).Get(ctx, "pg", metav1.GetOptions{})
	if d.Spec.Template.Annotations[redeployAt] == "" {
		t.Fatalf("deployment annotations = %v", d.Spec.Template.Annotations)
	}
	if err := c.Redeploy(ctx, "checkout"); err != nil {
		t.Fatal(err)
	}
	r, _ := c.Dynamic.Resource(rolloutGVR).Namespace(testNS).Get(ctx, "checkout", metav1.GetOptions{})
	if v, _, _ := unstructured.NestedString(r.Object, "spec", "template", "metadata", "annotations", redeployAt); v == "" {
		t.Fatalf("rollout = %v", r.Object)
	}
	if err := c.Redeploy(ctx, "nope"); err == nil || !strings.Contains(err.Error(), "nope") {
		t.Fatalf("Redeploy(nope) = %v", err)
	}
}

func TestWaitReadyIncludesRollouts(t *testing.T) {
	c, _ := fakeCluster(deployment("pg", 1, 1))
	withRollouts(c, fakeRollout("checkout", 2, 1))
	for _, names := range [][]string{nil, {"checkout"}} {
		err := c.WaitReady(context.Background(), time.Second, nil, names...)
		if err == nil || !strings.Contains(err.Error(), "rollout/checkout 1/2") {
			t.Fatalf("WaitReady(%v) = %v", names, err)
		}
	}
}

func TestLabelNamespace(t *testing.T) {
	c, cs := fakeCluster(&corev1.Namespace{ObjectMeta: metav1.ObjectMeta{Name: testNS}})
	want := map[string]string{"istio.io/dataplane-mode": "ambient", "istio.io/use-waypoint": "waypoint"}
	if err := c.LabelNamespace(context.Background(), want); err != nil {
		t.Fatal(err)
	}
	ns, _ := cs.CoreV1().Namespaces().Get(context.Background(), testNS, metav1.GetOptions{})
	if !reflect.DeepEqual(ns.Labels, want) {
		t.Fatalf("labels = %v", ns.Labels)
	}
}

func TestLabelNamespaceCreatesIt(t *testing.T) {
	c, cs := fakeCluster()
	if err := c.LabelNamespace(context.Background(), map[string]string{"a": "b"}); err != nil {
		t.Fatal(err)
	}
	ns, err := cs.CoreV1().Namespaces().Get(context.Background(), testNS, metav1.GetOptions{})
	if err != nil || ns.Labels["a"] != "b" {
		t.Fatalf("namespace %v, %v", ns, err)
	}
}

func TestWaitReadyIncludesCNPGClusters(t *testing.T) {
	cl := &unstructured.Unstructured{Object: map[string]any{
		"apiVersion": "postgresql.cnpg.io/v1", "kind": "Cluster", "metadata": map[string]any{"name": "pg", "namespace": testNS},
		"spec": map[string]any{"instances": int64(3)}, "status": map[string]any{"readyInstances": int64(2)}}}
	c, _ := fakeCluster()
	withRollouts(c, cl)
	for _, names := range [][]string{nil, {"pg"}} {
		if err := c.WaitReady(context.Background(), time.Second, nil, names...); err == nil || !strings.Contains(err.Error(), "cluster/pg 2/3") {
			t.Fatalf("WaitReady(%v) = %v", names, err)
		}
	}
}
