package main

import (
	"slices"
	"testing"

	appsv1 "k8s.io/api/apps/v1"
	autoscalingv2 "k8s.io/api/autoscaling/v2"
	corev1 "k8s.io/api/core/v1"
	metav1 "k8s.io/apimachinery/pkg/apis/meta/v1"
	"k8s.io/apimachinery/pkg/types"
	"k8s.io/client-go/kubernetes/fake"

	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
	"github.com/chinmay29hub/failcraft/cli/internal/kube"
	realrun "github.com/chinmay29hub/failcraft/cli/internal/run"
	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

func TestKubeMetricsReaderUsesModelIDsAndPodRestartDeltas(t *testing.T) {
	const ns = "failcraft-kube-metrics-test"
	const ready = `pods{box="dep",state="ready"}`
	const desired = `pods_desired{box="dep"}`
	const hpaDesired = `hpa_desired{box="scaler"}`
	const cpu = `hpa_metric_pct{box="scaler"}`
	const restarts = `restarts_total{box="dep"}`

	pod := func(name string, uid types.UID, restarts int32) *corev1.Pod {
		return &corev1.Pod{
			ObjectMeta: metav1.ObjectMeta{
				Name: name, UID: uid, Namespace: ns,
				Labels: map[string]string{"app.kubernetes.io/part-of": "failcraft", "app.kubernetes.io/name": "checkout"},
			},
			Status: corev1.PodStatus{ContainerStatuses: []corev1.ContainerStatus{{Name: "main", RestartCount: restarts}}},
		}
	}
	dep := &appsv1.Deployment{
		ObjectMeta: metav1.ObjectMeta{Name: "checkout", Namespace: ns},
		Spec:       appsv1.DeploymentSpec{Replicas: new(int32(4))},
		Status:     appsv1.DeploymentStatus{ReadyReplicas: 2},
	}
	hpa := &autoscalingv2.HorizontalPodAutoscaler{
		ObjectMeta: metav1.ObjectMeta{Name: "checkout", Namespace: ns},
		Status: autoscalingv2.HorizontalPodAutoscalerStatus{
			DesiredReplicas: 6,
			CurrentMetrics: []autoscalingv2.MetricStatus{{ContainerResource: &autoscalingv2.ContainerResourceMetricStatus{
				Name: corev1.ResourceCPU, Container: "main",
				Current: autoscalingv2.MetricValueStatus{AverageUtilization: new(int32(82))},
			}}},
		},
	}
	client := fake.NewSimpleClientset(dep, hpa, pod("checkout-a", "uid-a", 2), pod("checkout-b", "uid-b", 3))
	c := &kube.Cluster{Namespace: ns, Client: client}
	svcs := []stack.Service{{Name: "checkout", Kube: &stack.KubeWorkload{
		DeploymentID: "dep", Requests: stack.Resources{CPUMilli: 500},
		Autoscale: &stack.Autoscale{ID: "scaler", Kind: "hpa", CPUSource: "container_resource"},
	}}}
	read := kubeMetricReader(c, svcs)
	first, err := read(t.Context())
	if err != nil {
		t.Fatal(err)
	}
	if first.Gauges[ready] != 2 || first.Gauges[desired] != 4 || first.Gauges[hpaDesired] != 6 ||
		first.Gauges[cpu] != 82 || len(first.Counters) != 0 {
		t.Fatalf("first sample: %+v", first)
	}
	pods := client.CoreV1().Pods(ns)
	if _, err := pods.UpdateStatus(t.Context(), pod("checkout-a", "uid-a", 4), metav1.UpdateOptions{}); err != nil {
		t.Fatal(err)
	}
	if err := pods.Delete(t.Context(), "checkout-b", metav1.DeleteOptions{}); err != nil {
		t.Fatal(err)
	}
	if _, err := pods.Create(t.Context(), pod("checkout-b", "new-uid", 0), metav1.CreateOptions{}); err != nil {
		t.Fatal(err)
	}
	hpa.Status.CurrentMetrics = nil
	if _, err := client.AutoscalingV2().HorizontalPodAutoscalers(ns).UpdateStatus(t.Context(), hpa, metav1.UpdateOptions{}); err != nil {
		t.Fatal(err)
	}
	second, err := read(t.Context())
	if err != nil {
		t.Fatal(err)
	}
	if _, ok := second.Gauges[cpu]; ok || second.Counters[restarts] != 2 {
		t.Fatalf("second sample: %+v", second)
	}
	d := flashsale.Design{Boxes: []flashsale.Box{{ID: "dep", Kind: "deployment"}, {ID: "scaler", Kind: "autoscaler"}}}
	vocabulary := realrun.RealMetricIDs(d, nil)
	for _, id := range []string{ready, desired, hpaDesired, cpu, restarts} {
		if !slices.Contains(vocabulary, id) {
			t.Errorf("missing real metric ID %s", id)
		}
	}
}
