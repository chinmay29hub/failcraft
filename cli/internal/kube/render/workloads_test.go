package render

import (
	"math"
	"testing"

	appsv1 "k8s.io/api/apps/v1"
	corev1 "k8s.io/api/core/v1"
	"k8s.io/apimachinery/pkg/api/resource"

	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

func TestDeploymentControlResourcesAndRollingStrategy(t *testing.T) {
	d := preset(t, "12")
	group := box(d, "dep")
	group["cpu_limit_millis"] = 1400
	rollout := group["rollout"].(map[string]any)
	rollout["max_surge_pct"], rollout["max_unavailable_pct"] = 50, 0
	deploy := find[*appsv1.Deployment](t, mustRender(t, d), "Deployment", "checkout")
	rolling := deploy.Spec.Strategy.RollingUpdate
	if deploy.Spec.Strategy.Type != appsv1.RollingUpdateDeploymentStrategyType || rolling == nil ||
		rolling.MaxSurge == nil || rolling.MaxUnavailable == nil ||
		rolling.MaxSurge.String() != "50%" || rolling.MaxUnavailable.String() != "0%" {
		t.Fatalf("rolling strategy: %+v", deploy.Spec.Strategy)
	}
	pod := deploy.Spec.Template.Spec
	c := pod.Containers[0]
	if cpu := c.Resources.Requests.Cpu(); cpu.Cmp(resource.MustParse("1000m")) != 0 {
		t.Errorf("CPU request = %s", cpu)
	}
	if cpu := c.Resources.Limits.Cpu(); cpu.Cmp(resource.MustParse("1400m")) != 0 {
		t.Errorf("CPU limit = %s", cpu)
	}
	if mem := c.Resources.Requests.Memory(); mem.Cmp(resource.MustParse("256Mi")) != 0 {
		t.Errorf("memory request = %s", mem)
	}
	if _, ok := c.Resources.Limits[corev1.ResourceMemory]; ok {
		t.Errorf("unexpected memory limit: %v", c.Resources.Limits)
	}
	if c.Lifecycle == nil || c.Lifecycle.PreStop == nil || c.Lifecycle.PreStop.Sleep == nil || c.Lifecycle.PreStop.Sleep.Seconds != 2 {
		t.Fatalf("preStop = %+v", c.Lifecycle)
	}
	if pod.TerminationGracePeriodSeconds == nil || *pod.TerminationGracePeriodSeconds != 30 {
		t.Fatalf("grace seconds = %v", pod.TerminationGracePeriodSeconds)
	}
}

func TestDeploymentControlProbes(t *testing.T) {
	d := preset(t, "16")
	boxes := d["boxes"].([]any)
	// Chaos Mesh is planned separately. Keep the preset's probe setup in this render test.
	d["boxes"] = boxes[:len(boxes)-1]
	probe := box(d, "probes")["liveness"].(map[string]any)
	probe["initial_delay_ms"], probe["period_ms"], probe["timeout_ms"] = 2500, 10100, 1100

	deploy := find[*appsv1.Deployment](t, mustRender(t, d), "Deployment", "checkout")
	c := deploy.Spec.Template.Spec.Containers[0]
	if p := c.LivenessProbe; p == nil || p.HTTPGet == nil || p.HTTPGet.Path != "/readyz" ||
		p.HTTPGet.Port.IntValue() != 8080 || p.InitialDelaySeconds != 3 || p.PeriodSeconds != 11 ||
		p.TimeoutSeconds != 2 || p.FailureThreshold != 3 {
		t.Fatalf("liveness probe: %+v", p)
	}
	if p := c.ReadinessProbe; p == nil || p.HTTPGet == nil || p.HTTPGet.Path != "/healthz" {
		t.Fatalf("readiness probe: %+v", p)
	}
	if c.StartupProbe != nil {
		t.Fatal("disabled startup probe rendered")
	}
}

func TestDefaultWorkloadStillUsesServiceReadiness(t *testing.T) {
	deploy := find[*appsv1.Deployment](t, mustRender(t, preset(t, "1")), "Deployment", "checkout")
	c := deploy.Spec.Template.Spec.Containers[0]
	if c.ReadinessProbe == nil || c.ReadinessProbe.Exec == nil || c.LivenessProbe != nil || c.StartupProbe != nil {
		t.Fatalf("default workload probes: %+v", c)
	}
}

func TestCapacityQuota(t *testing.T) {
	manifest, err := CapacityQuota(ns, 2, stack.Resources{CPUMilli: 1000, MemMiB: 2048})
	if err != nil {
		t.Fatal(err)
	}
	q := find[*corev1.ResourceQuota](t, []Manifest{manifest}, "ResourceQuota", "failcraft-capacity")
	cpu := q.Spec.Hard[corev1.ResourceRequestsCPU]
	mem := q.Spec.Hard[corev1.ResourceRequestsMemory]
	if q.Namespace != ns || cpu.Cmp(resource.MustParse("2000m")) != 0 || mem.Cmp(resource.MustParse("4096Mi")) != 0 {
		t.Fatalf("capacity quota: %+v", q)
	}
	if _, err := CapacityQuota(ns, math.MaxInt, stack.Resources{CPUMilli: math.MaxInt, MemMiB: math.MaxInt}); err == nil {
		t.Fatal("overflowing capacity accepted")
	}
}

func TestCapacityWorkloadsFitQuotaAdmission(t *testing.T) {
	svcs := []stack.Service{
		{Name: "normal", Image: "image", CPUs: 2, MemEstimateMiB: 96},
		{Name: "attached", Image: "image", Kube: &stack.KubeWorkload{
			Requests: stack.Resources{CPUMilli: 500},
			Limits:   stack.Resources{CPUMilli: 1000},
		}},
	}
	ms, err := RenderWithCapacity(ns, "flashsale", svcs, 2, stack.Resources{CPUMilli: 4000, MemMiB: 1024})
	if err != nil {
		t.Fatal(err)
	}
	normal := find[*appsv1.Deployment](t, ms, "Deployment", "normal").Spec.Template.Spec.Containers[0]
	attached := find[*appsv1.Deployment](t, ms, "Deployment", "attached").Spec.Template.Spec.Containers[0]
	// A capped service requests one CPU, not its whole cap (see CapRequestMilli).
	if r := normal.Resources.Requests; r.Cpu().MilliValue() != 1000 || r.Memory().Value() != 96<<20 {
		t.Fatalf("existing service requests: %v", r)
	}
	if r := attached.Resources.Requests; r.Cpu().MilliValue() != 500 || r.Memory().Value() != 1<<20 {
		t.Fatalf("attached workload requests: %v", r)
	}
	find[*corev1.ResourceQuota](t, ms, "ResourceQuota", "failcraft-capacity")
}

// A box's cpu_cores is a cap (Docker's --cpus): it must not become an 8-CPU reservation that never schedules.
func TestCappedServiceRequestsOneCPU(t *testing.T) {
	for _, tc := range []struct {
		cpus      float64
		wantLimit int64
		wantReq   int64
	}{{8, 8000, 1000}, {0.5, 500, 500}} {
		ms, err := Render(ns, "flashsale", []stack.Service{{Name: "pg", Image: "image", CPUs: tc.cpus, MemEstimateMiB: 144}})
		if err != nil {
			t.Fatal(err)
		}
		c := find[*appsv1.Deployment](t, ms, "Deployment", "pg").Spec.Template.Spec.Containers[0]
		if c.Resources.Limits.Cpu().MilliValue() != tc.wantLimit || c.Resources.Requests.Cpu().MilliValue() != tc.wantReq || c.Resources.Requests.Memory().Value() != 144<<20 {
			t.Errorf("cpus %g: limits %v, requests %v", tc.cpus, c.Resources.Limits, c.Resources.Requests)
		}
	}
}
