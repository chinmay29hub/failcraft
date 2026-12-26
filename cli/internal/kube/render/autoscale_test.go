package render

import (
	"testing"

	appsv1 "k8s.io/api/apps/v1"
	autoscalingv2 "k8s.io/api/autoscaling/v2"
	corev1 "k8s.io/api/core/v1"
)

func TestWorkloadCPUHorizontalPodAutoscaler(t *testing.T) {
	ms := mustRender(t, preset(t, "11"))
	d := find[*appsv1.Deployment](t, ms, "Deployment", "checkout")
	h := find[*autoscalingv2.HorizontalPodAutoscaler](t, ms, "HorizontalPodAutoscaler", "checkout")
	if d.Spec.Replicas != nil || h.Spec.MinReplicas == nil || *h.Spec.MinReplicas != 4 || h.Spec.MaxReplicas != 40 ||
		h.Spec.Behavior != nil || h.Spec.ScaleTargetRef.Name != "checkout" || h.Spec.ScaleTargetRef.APIVersion != "apps/v1" ||
		h.Spec.ScaleTargetRef.Kind != "Deployment" || len(h.Spec.Metrics) != 1 {
		t.Fatalf("deployment replicas %v, HPA spec %+v", d.Spec.Replicas, h.Spec)
	}
	m := h.Spec.Metrics[0]
	if m.Type != autoscalingv2.ResourceMetricSourceType || m.Resource == nil || m.Resource.Name != corev1.ResourceCPU ||
		m.Resource.Target.AverageUtilization == nil || *m.Resource.Target.AverageUtilization != 70 {
		t.Fatalf("CPU metric: %+v", m)
	}
}

func TestContainerCPUAndP2dScaleDownWindow(t *testing.T) {
	d := preset(t, "11")
	hpa := box(d, "hpa")
	hpa["metric"].(map[string]any)["source"] = "container_resource"
	hpa["scale_down_window_ms"] = 1234
	h := find[*autoscalingv2.HorizontalPodAutoscaler](t, mustRender(t, d), "HorizontalPodAutoscaler", "checkout")
	m := h.Spec.Metrics[0]
	if m.Type != autoscalingv2.ContainerResourceMetricSourceType || m.ContainerResource == nil ||
		m.ContainerResource.Container != "main" || m.ContainerResource.Name != corev1.ResourceCPU {
		t.Fatalf("container CPU metric: %+v", m)
	}
	if h.Spec.Behavior == nil || h.Spec.Behavior.ScaleDown == nil || h.Spec.Behavior.ScaleDown.StabilizationWindowSeconds == nil ||
		*h.Spec.Behavior.ScaleDown.StabilizationWindowSeconds != 2 {
		t.Fatalf("scale-down behavior: %+v", h.Spec.Behavior)
	}
}

func TestCPUAutoscalerWithoutRequestKeepsFixedReplicas(t *testing.T) {
	d := preset(t, "11")
	delete(box(d, "dep"), "cpu_request_millis")
	ms := mustRender(t, d)
	for _, m := range ms {
		if m.Kind == "HorizontalPodAutoscaler" {
			t.Fatal("an inert modeled autoscaler produced an HPA")
		}
	}
	dep := find[*appsv1.Deployment](t, ms, "Deployment", "checkout")
	if dep.Spec.Replicas == nil || *dep.Spec.Replicas != 4 {
		t.Fatalf("fixed deployment replicas: %v", dep.Spec.Replicas)
	}
}

func TestQueueLagRendersKEDAScaledObject(t *testing.T) {
	d := preset(t, "8")
	dep := preset(t, "11")
	d["boxes"] = append(d["boxes"].([]any), box(dep, "dep"), map[string]any{
		"id": "scale", "kind": "autoscaler", "min_replicas": 0, "max_replicas": 4, "scale_down_window_ms": 300000,
		"metric": map[string]any{"kind": "queue_lag", "lag_threshold": 10, "activation_lag_threshold": 1,
			"allow_idle_consumers": false, "polling_interval_ms": 1500, "cooldown_ms": 30000},
	})
	box(d, "dep")["id"] = "wdep"
	d["links"] = append(d["links"].([]any),
		map[string]any{"from": "wdep", "to": "worker", "role": "manages"},
		map[string]any{"from": "scale", "to": "wdep", "role": "scales"})
	ms := mustRender(t, d)
	dp := find[*appsv1.Deployment](t, ms, "Deployment", "worker")
	so := find[map[string]any](t, ms, "ScaledObject", "worker")
	spec := so["spec"].(map[string]any)
	trig := spec["triggers"].([]any)[0].(map[string]any)
	md := trig["metadata"].(map[string]any)
	if dp.Spec.Replicas != nil || so["apiVersion"] != "keda.sh/v1alpha1" || spec["minReplicaCount"] != int64(0) ||
		spec["maxReplicaCount"] != int64(4) || spec["pollingInterval"] != int64(2) || spec["cooldownPeriod"] != int64(30) ||
		spec["scaleTargetRef"].(map[string]any)["name"] != "worker" || trig["type"] != "rabbitmq" ||
		md["queueName"] != "orders" || md["value"] != "10" || md["activationValue"] != "1" || md["hostFromEnv"] != "FAILCRAFT_AMQP" {
		t.Fatalf("scaled object %v, deployment replicas %v", so, dp.Spec.Replicas)
	}
	for _, m := range ms {
		if m.Kind == "HorizontalPodAutoscaler" && m.Name == "worker" {
			t.Fatal("KEDA worker also got an HPA")
		}
	}
}
