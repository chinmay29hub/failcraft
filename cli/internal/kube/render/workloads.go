package render

import (
	"fmt"
	"math"
	"strconv"

	appsv1 "k8s.io/api/apps/v1"
	corev1 "k8s.io/api/core/v1"
	"k8s.io/apimachinery/pkg/api/resource"
	metav1 "k8s.io/apimachinery/pkg/apis/meta/v1"
	"k8s.io/apimachinery/pkg/util/intstr"

	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

func applyWorkload(c *corev1.Container, pod *corev1.PodSpec, opts *stack.KubeWorkload) {
	c.Resources = corev1.ResourceRequirements{
		Requests: quantities(opts.Requests),
		Limits:   quantities(opts.Limits),
	}
	pod.TerminationGracePeriodSeconds = new(seconds(opts.Termination.GraceMS))
	if drain := seconds(opts.Termination.PreStopMS); drain > 0 {
		c.Lifecycle = &corev1.Lifecycle{PreStop: &corev1.LifecycleHandler{
			Sleep: &corev1.SleepAction{Seconds: drain},
		}}
	}
	if p := opts.Probes; p != nil {
		c.LivenessProbe = httpProbe(p.Liveness)
		c.StartupProbe = httpProbe(p.Startup)
		if p.Readiness != nil {
			c.ReadinessProbe = httpProbe(p.Readiness)
		}
	}
}

func quantities(r stack.Resources) corev1.ResourceList {
	out := corev1.ResourceList{}
	if r.CPUMilli > 0 {
		out[corev1.ResourceCPU] = *resource.NewMilliQuantity(int64(r.CPUMilli), resource.DecimalSI)
	}
	if r.MemMiB > 0 {
		out[corev1.ResourceMemory] = *resource.NewQuantity(int64(r.MemMiB)<<20, resource.BinarySI)
	}
	return out
}

func httpProbe(p *stack.Probe) *corev1.Probe {
	if p == nil {
		return nil
	}
	return &corev1.Probe{
		ProbeHandler: corev1.ProbeHandler{HTTPGet: &corev1.HTTPGetAction{
			Path: p.Path,
			Port: intstr.FromInt32(p.Port),
		}},
		InitialDelaySeconds: int32(min(seconds(p.InitialDelayMS), math.MaxInt32)), //nolint:gosec // clamped
		PeriodSeconds:       int32(min(seconds(p.PeriodMS), math.MaxInt32)),       //nolint:gosec // clamped
		TimeoutSeconds:      int32(min(seconds(p.TimeoutMS), math.MaxInt32)),      //nolint:gosec // clamped
		FailureThreshold:    int32(min(p.FailureThreshold, math.MaxInt32)),        //nolint:gosec // clamped
	}
}

// ensureQuotaRequests supplies the request types required for quota admission.
func ensureQuotaRequests(c *corev1.Container) {
	if c.Resources.Requests == nil {
		c.Resources.Requests = make(corev1.ResourceList)
	}
	defaults := corev1.ResourceList{
		corev1.ResourceCPU:    *resource.NewMilliQuantity(1, resource.DecimalSI),
		corev1.ResourceMemory: *resource.NewQuantity(1<<20, resource.BinarySI),
	}
	for name, minimum := range defaults {
		if _, ok := c.Resources.Requests[name]; ok {
			continue
		}
		// Kubernetes uses a limit as the request when the request is absent.
		if limit, ok := c.Resources.Limits[name]; ok {
			c.Resources.Requests[name] = limit.DeepCopy()
		} else {
			c.Resources.Requests[name] = minimum
		}
	}
}

// seconds rounds up because Kubernetes lifecycle and probe fields use whole seconds.
func seconds(ms int) int64 {
	whole := int64(ms / 1000)
	if ms%1000 > 0 {
		whole++
	}
	return whole
}

func rollingStrategy(r stack.Rollout) appsv1.DeploymentStrategy {
	return appsv1.DeploymentStrategy{
		Type: appsv1.RollingUpdateDeploymentStrategyType,
		RollingUpdate: &appsv1.RollingUpdateDeployment{
			MaxSurge:       new(intstr.FromString(strconv.Itoa(r.MaxSurgePct) + "%")),
			MaxUnavailable: new(intstr.FromString(strconv.Itoa(r.MaxUnavailablePct) + "%")),
		},
	}
}

// CapacityQuota caps workload requests at the modeled total node capacity.
func CapacityQuota(ns string, nodes int, node stack.Resources) (Manifest, error) {
	n, cpu, mem := int64(nodes), int64(node.CPUMilli), int64(node.MemMiB)
	if n <= 0 || cpu <= 0 || mem <= 0 || cpu > math.MaxInt64/n || mem > (math.MaxInt64>>20)/n {
		return Manifest{}, fmt.Errorf("invalid Kubernetes capacity: %d node(s), %dm CPU and %dMi memory per node", n, cpu, mem)
	}
	q := &corev1.ResourceQuota{
		TypeMeta:   metav1.TypeMeta{APIVersion: "v1", Kind: "ResourceQuota"},
		ObjectMeta: metav1.ObjectMeta{Name: "failcraft-capacity", Namespace: ns},
		Spec: corev1.ResourceQuotaSpec{Hard: corev1.ResourceList{
			corev1.ResourceRequestsCPU:    *resource.NewMilliQuantity(n*cpu, resource.DecimalSI),
			corev1.ResourceRequestsMemory: *resource.NewQuantity(n*mem<<20, resource.BinarySI),
		}},
	}
	return Manifest{APIVersion: q.APIVersion, Kind: q.Kind, Name: q.Name, Obj: q}, nil
}
