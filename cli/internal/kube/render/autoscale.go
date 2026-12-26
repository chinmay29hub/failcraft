package render

import (
	"fmt"
	"math"
	"strconv"

	appsv1 "k8s.io/api/apps/v1"
	autoscalingv2 "k8s.io/api/autoscaling/v2"
	corev1 "k8s.io/api/core/v1"
	metav1 "k8s.io/apimachinery/pkg/apis/meta/v1"

	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

func cpuAutoscaler(meta metav1.ObjectMeta, a *stack.Autoscale) (*autoscalingv2.HorizontalPodAutoscaler, error) {
	if a.Min < 1 || a.Max < a.Min || a.Max > math.MaxInt32 || a.CPUTargetPct < 1 || a.CPUTargetPct > 1000 {
		return nil, fmt.Errorf("autoscaler %s: invalid replica bounds or CPU target", a.ID)
	}
	if a.ScaleDownWindowMS < 0 || a.ScaleDownWindowMS > 3_600_000 {
		return nil, fmt.Errorf("autoscaler %s: scale-down window must be between 0 and 3600000 ms", a.ID)
	}
	target := autoscalingv2.MetricTarget{
		Type:               autoscalingv2.UtilizationMetricType,
		AverageUtilization: new(int32(a.CPUTargetPct)), //nolint:gosec // checked above
	}
	var cpu autoscalingv2.MetricSpec
	switch a.CPUSource {
	case "resource":
		cpu = autoscalingv2.MetricSpec{Type: autoscalingv2.ResourceMetricSourceType, Resource: &autoscalingv2.ResourceMetricSource{
			Name: corev1.ResourceCPU, Target: target,
		}}
	case "container_resource":
		cpu = autoscalingv2.MetricSpec{Type: autoscalingv2.ContainerResourceMetricSourceType, ContainerResource: &autoscalingv2.ContainerResourceMetricSource{
			Name: corev1.ResourceCPU, Container: "main", Target: target,
		}}
	default:
		return nil, fmt.Errorf("autoscaler %s: unknown CPU source %q", a.ID, a.CPUSource)
	}
	out := &autoscalingv2.HorizontalPodAutoscaler{
		TypeMeta:   metav1.TypeMeta{APIVersion: autoscalingv2.SchemeGroupVersion.String(), Kind: "HorizontalPodAutoscaler"},
		ObjectMeta: meta,
		Spec: autoscalingv2.HorizontalPodAutoscalerSpec{
			ScaleTargetRef: autoscalingv2.CrossVersionObjectReference{
				APIVersion: appsv1.SchemeGroupVersion.String(), Kind: "Deployment", Name: meta.Name,
			},
			MinReplicas: new(int32(a.Min)), //nolint:gosec // checked above
			MaxReplicas: int32(a.Max),      //nolint:gosec // checked above
			Metrics:     []autoscalingv2.MetricSpec{cpu},
		},
	}
	if a.ScaleDownWindowMS != 300_000 {
		out.Spec.Behavior = &autoscalingv2.HorizontalPodAutoscalerBehavior{
			ScaleDown: &autoscalingv2.HPAScalingRules{
				StabilizationWindowSeconds: new(int32(seconds(a.ScaleDownWindowMS))), //nolint:gosec // checked above
			},
		}
	}
	return out, nil
}

const kedaAPI = "keda.sh/v1alpha1"

// scaledObject scales a worker Deployment on its RabbitMQ queue length. The trigger reads the broker URL from the
// Deployment's FAILCRAFT_AMQP, so no credential lands in the object.
// shortcut: allow_idle_consumers is Kafka-only and ignored; the broker URL goes through Toxiproxy, so a broker fault also blinds KEDA.
func scaledObject(ns, name string, a *stack.Autoscale) (Manifest, error) {
	k := a.KEDA
	if k == nil || k.Queue == "" || k.LagThreshold < 1 || k.ActivationLagThreshold < 0 || a.Min < 0 || a.Max < max(1, a.Min) {
		return Manifest{}, fmt.Errorf("autoscaler %s: needs a queue, lag_threshold >= 1 and valid replica bounds", a.ID)
	}
	if k.PollingIntervalMS < 0 || k.CooldownMS < 0 {
		return Manifest{}, fmt.Errorf("autoscaler %s: negative polling interval or cooldown", a.ID)
	}
	spec := map[string]any{
		"scaleTargetRef":  map[string]any{"apiVersion": "apps/v1", "kind": "Deployment", "name": name},
		"minReplicaCount": int64(a.Min),
		"maxReplicaCount": int64(a.Max),
		"triggers": []any{map[string]any{"type": "rabbitmq", "metadata": map[string]any{
			"protocol": "amqp", "mode": "QueueLength", "queueName": k.Queue, "hostFromEnv": "FAILCRAFT_AMQP",
			"value": strconv.Itoa(k.LagThreshold), "activationValue": strconv.Itoa(k.ActivationLagThreshold),
		}}},
	}
	if k.PollingIntervalMS > 0 {
		spec["pollingInterval"] = seconds(k.PollingIntervalMS)
	}
	if k.CooldownMS > 0 {
		spec["cooldownPeriod"] = seconds(k.CooldownMS)
	}
	return gatewayManifest(kedaAPI, "ScaledObject", ns, name, spec), nil
}
