package flashsale

import (
	"slices"
	"strings"
	"testing"
)

func TestKubeOfDefaults(t *testing.T) {
	d := mustDesign(t, presetRaw(t, 1))
	got, err := KubeOf(d, "checkout")
	if err != nil {
		t.Fatal(err)
	}
	if got.Replicas != 2 || got.DeploymentID != "" || got.Autoscale != nil || got.Probes != nil ||
		got.Rollout.Kind != "none" || got.Rollout.MaxSurgePct != 25 || got.Rollout.MaxUnavailablePct != 25 {
		t.Fatalf("preset 1 workload: %+v", got)
	}
}

func TestKubeOfDeployment(t *testing.T) {
	d := mustDesign(t, presetRaw(t, 12))
	got, err := KubeOf(d, "checkout")
	if err != nil {
		t.Fatal(err)
	}
	if got.DeploymentID != "dep" || got.Requests.CPUMilli != 1000 || got.Requests.MemMiB != 256 ||
		got.Limits.CPUMilli != 0 || got.Limits.MemMiB != 0 || got.Termination.PreStopMS != 2000 ||
		got.Termination.GraceMS != 30000 || got.Termination.EndpointLagMS != 1000 ||
		got.Rollout.Kind != "rolling_update" || got.Rollout.AtMS != 30000 || got.Rollout.SetReplicas != nil {
		t.Fatalf("preset 12 workload: %+v", got)
	}
}

func TestKubeOfAutoscalerAndProbes(t *testing.T) {
	d := mustDesign(t, presetRaw(t, 11))
	hpa, err := KubeOf(d, "checkout")
	if err != nil {
		t.Fatal(err)
	}
	if a := hpa.Autoscale; a == nil || a.Kind != "hpa" || a.Min != 4 || a.Max != 40 ||
		a.CPUTargetPct != 70 || a.CPUSource != "resource" || a.ScaleDownWindowMS != 300000 || a.KEDA != nil {
		t.Fatalf("preset 11 autoscaler: %+v", a)
	}

	probeDesign := mustDesign(t, presetRaw(t, 16))
	withProbes, err := KubeOf(probeDesign, "checkout")
	if err != nil {
		t.Fatal(err)
	}
	p := withProbes.Probes
	if p == nil || p.Startup != nil || p.Liveness == nil || p.Readiness == nil {
		t.Fatalf("preset 16 probes: %+v", p)
	}
	if p.Liveness.Path != "/readyz" || p.Readiness.Path != "/healthz" || p.Liveness.Port != 8080 ||
		p.Liveness.PeriodMS != 10000 || p.Liveness.TimeoutMS != 1000 || p.Liveness.FailureThreshold != 3 {
		t.Fatalf("unexpected liveness/readiness probes: %+v %+v", p.Liveness, p.Readiness)
	}
}

func TestKubeSpecsMatchLandedWire(t *testing.T) {
	d := mustDesign(t, presetRaw(t, 17))
	g, err := GatewayOf(d)
	if err != nil {
		t.Fatal(err)
	}
	if g == nil || g.ID != "gw" || g.Backend != "lb" || g.TimeoutMS != 3000 ||
		g.Retry.Retries != 2 || g.Retry.PerTryTimeoutMS != 500 || g.Retry.Backoff.Kind != "none" {
		t.Fatalf("preset 17 gateway: %+v", g)
	}
	m, err := MeshOf(d)
	if err != nil {
		t.Fatal(err)
	}
	if m == nil || m.DeploymentID != "dep" || m.RetryBudgetPct != 20 || m.Outlier.Consecutive5xx != 5 ||
		m.Outlier.MaxEjectionPct != 10 || m.Sidecar.MaxConcurrency != 64 || m.Sidecar.CPULimitMilli != 1000 {
		t.Fatalf("preset 17 mesh: %+v", m)
	}
	chaos, err := ChaosOf(d)
	if err != nil {
		t.Fatal(err)
	}
	if len(chaos) != 1 || chaos[0].Target != "stock_store" || chaos[0].AtMS != 20000 ||
		chaos[0].Fault.Kind != "latency" || chaos[0].Fault.DurationMS != 30000 || len(chaos[0].Fault.Add) == 0 {
		t.Fatalf("preset 17 chaos: %+v", chaos)
	}
	if want := []string{"chaos-mesh", "envoy-gateway", "metrics-server", "ztunnel"}; !slices.Equal(AddonsFor(d), want) {
		t.Fatalf("preset 17 add-ons: %q, want %q", AddonsFor(d), want)
	}
}

func TestKubeClusterAndQueueScaling(t *testing.T) {
	d := mustDesign(t, []byte(`{
		"boxes": [
			{"id":"capacity","kind":"cluster","nodes":2,"node_cpu_millis":1000,"node_memory_mib":2048,
			 "node_autoscaler":{"kind":"none"}},
			{"id":"worker","kind":"worker","replicas":1},
			{"id":"consumer","kind":"deployment","memory_request_mib":128,
			 "startup":{"scheduling":{"kind":"constant","ns":0},"image_pull":{"kind":"constant","ns":0},"app_init":{"kind":"constant","ns":0}},
			 "termination":{"pre_stop_ms":0,"grace_ms":30000,"endpoint_lag_ms":1000},"rollout":{"kind":"none"}},
			{"id":"scale","kind":"autoscaler","min_replicas":0,"max_replicas":4,"scale_down_window_ms":300000,
			 "metric":{"kind":"queue_lag","lag_threshold":10,"activation_lag_threshold":1,"allow_idle_consumers":true,
			 "polling_interval_ms":1000,"cooldown_ms":2500}}
		],
		"links":[
			{"from":"consumer","to":"worker","role":"manages"},
			{"from":"scale","to":"consumer","role":"scales"}
		]
	}`))
	c, err := ClusterOf(d)
	if err != nil {
		t.Fatal(err)
	}
	if c == nil || c.Nodes != 2 || c.CPUMilliPerNode != 1000 || c.MemMiBPerNode != 2048 || c.NodeAutoscaler.Kind != "none" {
		t.Fatalf("cluster: %+v", c)
	}
	s, err := KubeOf(d, "worker")
	if err != nil {
		t.Fatal(err)
	}
	a := s.Autoscale
	if a == nil || a.Kind != "keda" || a.Min != 0 || a.Max != 4 || a.KEDA == nil ||
		a.KEDA.ActivationLagThreshold != 1 || a.KEDA.LagThreshold != 10 || !a.KEDA.AllowIdle ||
		a.KEDA.PollingIntervalMS != 1000 || a.KEDA.CooldownMS != 2500 {
		t.Fatalf("queue autoscaler: %+v", a)
	}
	if want := []string{"envoy-gateway", "keda", "metrics-server"}; !slices.Equal(AddonsFor(d), want) {
		t.Fatalf("queue scaling add-ons: %q, want %q", AddonsFor(d), want)
	}
}

func TestKubeGatewayFront(t *testing.T) {
	d := mustDesign(t, presetRaw(t, 17))
	if err := kubeFront(d); err != nil {
		t.Fatal(err)
	}
	for i, l := range d.Links {
		if l.From == "gw" && l.Role == "http" {
			d.Links[i].To = "checkout"
		}
	}
	if err := kubeFront(d); err != nil {
		t.Fatal(err)
	}
	for i, l := range d.Links {
		if l.From == "buyers" && l.Role == "http" {
			d.Links[i].To = "checkout"
		}
	}
	if err := kubeFront(d); err == nil || !strings.Contains(err.Error(), "buyer") {
		t.Fatalf("direct buyer to checkout error: %v", err)
	}
}

func TestKubeUnsupportedByTarget(t *testing.T) {
	d := mustDesign(t, presetRaw(t, 11))
	want := []string{
		"box dep: kind deployment runs only on the Kubernetes target (--target k8s)",
		"box hpa: kind autoscaler runs only on the Kubernetes target (--target k8s)",
	}
	if got := d.Unsupported(); !slices.Equal(got, want) {
		t.Fatalf("Docker reasons: %q, want %q", got, want)
	}
	if got := d.UnsupportedFor("k8s"); len(got) != 0 {
		t.Fatalf("Kubernetes reasons: %q", got)
	}
	o := renderOpts(t)
	o.Target, o.Namespace = "k8s", "failcraft-test"
	if _, err := Services(d, o); err != nil {
		t.Fatalf("Kubernetes CPU autoscaler: %v", err)
	}
}

func TestMeshLBUsesClusterIP(t *testing.T) {
	raw := edit(t, presetRaw(t, 17), func(b, l []any) ([]any, []any) {
		var kept []any
		for _, x := range b {
			if x.(map[string]any)["kind"] != "chaos" {
				kept = append(kept, x)
			}
		}
		return kept, l
	})
	o := renderOpts(t)
	o.Target, o.Namespace = "k8s", "failcraft-flashsale"
	svcs, err := Services(mustDesign(t, raw), o)
	if err != nil {
		t.Fatal(err)
	}
	for _, s := range svcs {
		if s.Kind != "load_balancer" {
			continue
		}
		conf := s.Files[0].Content
		if !strings.Contains(conf, "server checkout.failcraft-flashsale.svc.cluster.local:8080;") || strings.Contains(conf, " resolve;") {
			t.Fatalf("nginx conf:\n%s", conf)
		}
		return
	}
	t.Fatal("no load balancer")
}

func TestPreset17RendersOnKubernetes(t *testing.T) {
	o := renderOpts(t)
	o.Target, o.Namespace = "k8s", "failcraft-flashsale"
	if _, err := Services(mustDesign(t, presetRaw(t, 17)), o); err != nil {
		t.Fatal(err)
	}
}
