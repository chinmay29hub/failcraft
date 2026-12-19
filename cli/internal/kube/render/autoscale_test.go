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
