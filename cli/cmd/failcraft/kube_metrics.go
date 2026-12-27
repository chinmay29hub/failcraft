package main

import (
	"context"
	"slices"

	autoscalingv2 "k8s.io/api/autoscaling/v2"
	corev1 "k8s.io/api/core/v1"
	apierrors "k8s.io/apimachinery/pkg/api/errors"
	metav1 "k8s.io/apimachinery/pkg/apis/meta/v1"
	"k8s.io/apimachinery/pkg/types"

	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
	"github.com/chinmay29hub/failcraft/cli/internal/kube"
	realrun "github.com/chinmay29hub/failcraft/cli/internal/run"
	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

type kubeContainer struct {
	pod  types.UID
	name string
}

func kubeMetricReader(c *kube.Cluster, svcs []stack.Service) func(context.Context) (realrun.KubeMetrics, error) {
	workloads := slices.DeleteFunc(slices.Clone(svcs), func(s stack.Service) bool { return s.Kube == nil })
	if len(workloads) == 0 {
		return nil
	}
	var previous map[kubeContainer]int32
	return func(ctx context.Context) (realrun.KubeMetrics, error) {
		out := realrun.KubeMetrics{Gauges: make(map[string]float64), Counters: make(map[string]uint64)}
		pods, err := c.Client.CoreV1().Pods(c.Namespace).List(ctx, metav1.ListOptions{
			LabelSelector: "app.kubernetes.io/part-of=failcraft",
		})
		if err != nil {
			return out, err
		}
		current := make(map[kubeContainer]int32)
		for _, s := range workloads {
			dep, err := c.Client.AppsV1().Deployments(c.Namespace).Get(ctx, s.Name, metav1.GetOptions{})
			if err != nil {
				return out, err
			}
			box := s.Kube.DeploymentID
			desired := int32(1) // API default when no scale has been recorded yet
			if dep.Spec.Replicas != nil {
				desired = *dep.Spec.Replicas
			}
			out.Gauges[flashsale.MetricID("pods", "box", box, "state", "ready")] = float64(dep.Status.ReadyReplicas)
			out.Gauges[flashsale.MetricID("pods_desired", "box", box)] = float64(desired)
			for _, p := range pods.Items {
				if p.Labels["app.kubernetes.io/name"] != s.Name {
					continue
				}
				for _, status := range p.Status.ContainerStatuses {
					key := kubeContainer{pod: p.UID, name: status.Name}
					current[key] = status.RestartCount
					if before := previous[key]; previous != nil && status.RestartCount > before {
						out.Counters[flashsale.MetricID("restarts_total", "box", box)] += uint64(status.RestartCount - before) //nolint:gosec // nonnegative delta
					}
				}
			}
			if a := s.Kube.Autoscale; a != nil && a.Kind == "hpa" {
				desiredID := flashsale.MetricID("hpa_desired", "box", a.ID)
				out.Gauges[desiredID] = float64(desired)
				if s.Kube.CPUAutoscaling() {
					hpa, err := c.Client.AutoscalingV2().HorizontalPodAutoscalers(c.Namespace).Get(ctx, s.Name, metav1.GetOptions{})
					if apierrors.IsNotFound(err) {
						continue
					}
					if err != nil {
						return out, err
					}
					if hpa.Status.DesiredReplicas > 0 {
						out.Gauges[desiredID] = float64(hpa.Status.DesiredReplicas)
					}
					if v := cpuUtilization(hpa, a.CPUSource); v != nil {
						out.Gauges[flashsale.MetricID("hpa_metric_pct", "box", a.ID)] = float64(*v)
					}
				}
			}
		}
		previous = current
		return out, nil
	}
}

func cpuUtilization(hpa *autoscalingv2.HorizontalPodAutoscaler, source string) *int32 {
	for _, metric := range hpa.Status.CurrentMetrics {
		if source == "container_resource" {
			c := metric.ContainerResource
			if c != nil && c.Name == corev1.ResourceCPU && c.Container == "main" {
				return c.Current.AverageUtilization
			}
		} else if r := metric.Resource; r != nil && r.Name == corev1.ResourceCPU {
			return r.Current.AverageUtilization
		}
	}
	return nil
}
