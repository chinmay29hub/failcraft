package flashsale

import (
	"encoding/json"
	"fmt"
	"slices"

	"github.com/chinmay29hub/failcraft/cli/internal/addons"
	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

// KubeSpec describes the controls attached to a checkout or worker workload.
type KubeSpec struct {
	DeploymentID string
	Replicas     int
	Requests     stack.Resources
	Limits       stack.Resources
	Rollout      stack.Rollout
	Termination  stack.Termination
	Autoscale    *stack.Autoscale
	Probes       *stack.Probes
}

type deploymentWire struct {
	CPURequestMilli int `json:"cpu_request_millis"`
	CPULimitMilli   int `json:"cpu_limit_millis"`
	MemoryRequest   int `json:"memory_request_mib"`
	Termination     struct {
		PreStopMS     int `json:"pre_stop_ms"`
		GraceMS       int `json:"grace_ms"`
		EndpointLagMS int `json:"endpoint_lag_ms"`
	} `json:"termination"`
	Rollout struct {
		Kind              string `json:"kind"`
		AtMS              int    `json:"at_ms"`
		MaxSurgePct       int    `json:"max_surge_pct"`
		MaxUnavailablePct int    `json:"max_unavailable_pct"`
		SetReplicas       *int   `json:"set_replicas"`
		Steps             []struct {
			Kind       string `json:"kind"`
			WeightPct  int    `json:"weight_pct"`
			DurationMS *int   `json:"duration_ms"`
		} `json:"steps"`
		ErrorRate       float64 `json:"error_rate"`
		AbortAtMS       *int    `json:"abort_at_ms"`
		AutoPromotionMS *int    `json:"auto_promotion_ms"`
	} `json:"rollout"`
}

type autoscalerWire struct {
	Min               int `json:"min_replicas"`
	Max               int `json:"max_replicas"`
	ScaleDownWindowMS int `json:"scale_down_window_ms"`
	Metric            struct {
		Kind                   string `json:"kind"`
		TargetPct              int    `json:"target_pct"`
		Source                 string `json:"source"`
		LagThreshold           int    `json:"lag_threshold"`
		ActivationLagThreshold int    `json:"activation_lag_threshold"`
		AllowIdle              bool   `json:"allow_idle_consumers"`
		PollingIntervalMS      int    `json:"polling_interval_ms"`
		CooldownMS             int    `json:"cooldown_ms"`
	} `json:"metric"`
}

type probeWire struct {
	Enabled          bool   `json:"enabled"`
	Check            string `json:"check"`
	InitialDelayMS   int    `json:"initial_delay_ms"`
	PeriodMS         int    `json:"period_ms"`
	TimeoutMS        int    `json:"timeout_ms"`
	FailureThreshold int    `json:"failure_threshold"`
}

type probesWire struct {
	Liveness  probeWire `json:"liveness"`
	Readiness probeWire `json:"readiness"`
	Startup   probeWire `json:"startup"`
}

// KubeOf reads P2d's attachment links and keeps the input timings in milliseconds.
func KubeOf(d Design, id string) (KubeSpec, error) {
	i := slices.IndexFunc(d.Boxes, func(b Box) bool { return b.ID == id })
	if i < 0 || (d.Boxes[i].Kind != "checkout" && d.Boxes[i].Kind != "worker") {
		return KubeSpec{}, fmt.Errorf("box %s: Kubernetes workload must be a checkout or worker", id)
	}
	workload, err := decodeKubeBox[struct {
		Replicas int `json:"replicas"`
	}](d.Boxes[i])
	if err != nil {
		return KubeSpec{}, err
	}
	if workload.Replicas < 1 {
		return KubeSpec{}, fmt.Errorf("box %s: workload needs replicas >= 1", id)
	}
	spec := KubeSpec{
		Replicas: workload.Replicas,
		Rollout:  stack.Rollout{Kind: "none", MaxSurgePct: 25, MaxUnavailablePct: 25},
	}
	deployment, err := kubeBox(d, "deployment", "manages", id)
	if err != nil || deployment.ID == "" {
		return spec, err
	}
	cfg, err := decodeKubeBox[deploymentWire](deployment)
	if err != nil {
		return KubeSpec{}, err
	}
	spec.DeploymentID = deployment.ID
	spec.Requests = stack.Resources{CPUMilli: cfg.CPURequestMilli, MemMiB: cfg.MemoryRequest}
	spec.Limits = stack.Resources{CPUMilli: cfg.CPULimitMilli}
	spec.Termination = stack.Termination(cfg.Termination)
	switch cfg.Rollout.Kind {
	case "none":
	case "rolling_update":
		r := cfg.Rollout
		spec.Rollout = stack.Rollout{Kind: r.Kind, AtMS: r.AtMS, MaxSurgePct: r.MaxSurgePct, MaxUnavailablePct: r.MaxUnavailablePct, SetReplicas: r.SetReplicas}
	case "canary", "blue_green":
		if d.Boxes[i].Kind != "checkout" {
			return KubeSpec{}, fmt.Errorf("box %s: a %s rollout needs the deployment to manage a checkout", deployment.ID, cfg.Rollout.Kind)
		}
		r := cfg.Rollout
		spec.Rollout = stack.Rollout{Kind: r.Kind, AtMS: r.AtMS, MaxSurgePct: 25, MaxUnavailablePct: 0,
			ErrorRate: r.ErrorRate, AbortAtMS: r.AbortAtMS, AutoPromotionMS: r.AutoPromotionMS}
		for _, st := range r.Steps {
			step := stack.RolloutStep{Kind: st.Kind, WeightPct: st.WeightPct}
			if st.DurationMS != nil {
				step.PauseMS = *st.DurationMS
			}
			spec.Rollout.Steps = append(spec.Rollout.Steps, step)
		}
	default:
		return KubeSpec{}, fmt.Errorf("box %s: unknown rollout %q", deployment.ID, cfg.Rollout.Kind)
	}
	spec.Autoscale, err = scaleOf(d, deployment.ID)
	if err != nil {
		return KubeSpec{}, err
	}
	spec.Probes, err = probesOf(d, deployment.ID)
	return spec, err
}

func scaleOf(d Design, deployment string) (*stack.Autoscale, error) {
	box, err := kubeBox(d, "autoscaler", "scales", deployment)
	if err != nil || box.ID == "" {
		return nil, err
	}
	a, err := decodeKubeBox[autoscalerWire](box)
	if err != nil {
		return nil, err
	}
	scale := &stack.Autoscale{ID: box.ID, Min: a.Min, Max: a.Max, ScaleDownWindowMS: a.ScaleDownWindowMS}
	switch a.Metric.Kind {
	case "cpu":
		scale.Kind = "hpa"
		scale.CPUTargetPct = a.Metric.TargetPct
		scale.CPUSource = a.Metric.Source
	case "queue_lag":
		scale.Kind = "keda"
		scale.KEDA = &stack.KEDATrigger{
			LagThreshold:           a.Metric.LagThreshold,
			ActivationLagThreshold: a.Metric.ActivationLagThreshold,
			AllowIdle:              a.Metric.AllowIdle,
			PollingIntervalMS:      a.Metric.PollingIntervalMS,
			CooldownMS:             a.Metric.CooldownMS,
		}
	default:
		return nil, fmt.Errorf("box %s: unknown autoscaler metric %q", box.ID, a.Metric.Kind)
	}
	return scale, nil
}

func probesOf(d Design, deployment string) (*stack.Probes, error) {
	box, err := kubeBox(d, "health_probes", "probes", deployment)
	if err != nil || box.ID == "" {
		return nil, err
	}
	p, err := decodeKubeBox[probesWire](box)
	if err != nil {
		return nil, err
	}
	return &stack.Probes{Liveness: kubeProbe(p.Liveness), Readiness: kubeProbe(p.Readiness), Startup: kubeProbe(p.Startup)}, nil
}

func kubeProbe(p probeWire) *stack.Probe {
	if !p.Enabled {
		return nil
	}
	path := "/healthz"
	if p.Check == "database" {
		path = "/readyz"
	}
	return &stack.Probe{
		Path:             path,
		Port:             8080,
		InitialDelayMS:   p.InitialDelayMS,
		PeriodMS:         p.PeriodMS,
		TimeoutMS:        p.TimeoutMS,
		FailureThreshold: p.FailureThreshold,
	}
}

type ClusterSpec struct {
	Nodes           int `json:"nodes"`
	CPUMilliPerNode int `json:"node_cpu_millis"`
	MemMiBPerNode   int `json:"node_memory_mib"`
	NodeAutoscaler  struct {
		Kind          string          `json:"kind"`
		MaxNodes      int             `json:"max_nodes"`
		ProvisionTime json.RawMessage `json:"provision_time"`
	} `json:"node_autoscaler"`
}

// ClusterOf returns the optional cluster capacity settings.
func ClusterOf(d Design) (*ClusterSpec, error) {
	box, err := kubeBox(d, "cluster", "", "")
	if err != nil || box.ID == "" {
		return nil, err
	}
	return decodeKubeBox[ClusterSpec](box)
}

type HopRetry struct {
	Retries         int `json:"retries"`
	PerTryTimeoutMS int `json:"per_try_timeout_ms"`
	Backoff         struct {
		Kind   string `json:"kind"`
		MS     int    `json:"ms"`
		BaseMS int    `json:"base_ms"`
		CapMS  int    `json:"cap_ms"`
	} `json:"backoff"`
}

type GatewaySpec struct {
	ID        string   `json:"id"`
	Backend   string   `json:"-"`
	TimeoutMS int      `json:"timeout_ms"`
	Retry     HopRetry `json:"retry"`
	Tech      string   `json:"tech"` // "" or envoy_gateway | traefik
}

// GatewayOf resolves the gateway configuration and its HTTP backend.
func GatewayOf(d Design) (*GatewaySpec, error) {
	box, err := kubeBox(d, "gateway", "", "")
	if err != nil || box.ID == "" {
		return nil, err
	}
	g, err := decodeKubeBox[GatewaySpec](box)
	if err != nil {
		return nil, err
	}
	if g.Tech == "" {
		g.Tech = "envoy_gateway"
	}
	g.Backend = d.HTTPNext(box.ID)
	return g, nil
}

type MeshSpec struct {
	DeploymentID   string   `json:"-"`
	Retry          HopRetry `json:"retry"`
	RetryBudgetPct int      `json:"retry_budget_pct"`
	Outlier        struct {
		Enabled        bool `json:"enabled"`
		Consecutive5xx int  `json:"consecutive_5xx"`
		BaseEjectionMS int  `json:"base_ejection_ms"`
		MaxEjectionPct int  `json:"max_ejection_pct"`
	} `json:"outlier"`
	Sidecar struct {
		MaxConcurrency  int             `json:"max_concurrency"`
		MaxPending      int             `json:"max_pending"`
		CPURequestMilli int             `json:"cpu_request_millis"`
		CPULimitMilli   int             `json:"cpu_limit_millis"`
		CPUPerRequest   json.RawMessage `json:"cpu_per_request"`
	} `json:"sidecar"`
}

// MeshOf returns the optional service mesh settings and managed deployment.
func MeshOf(d Design) (*MeshSpec, error) {
	box, err := kubeBox(d, "service_mesh", "", "")
	if err != nil || box.ID == "" {
		return nil, err
	}
	m, err := decodeKubeBox[MeshSpec](box)
	if err != nil {
		return nil, err
	}
	m.DeploymentID = d.linkTarget(box.ID, "sidecar")
	return m, nil
}

type ChaosSpec struct {
	ID     string `json:"id"`
	Target string `json:"target"`
	AtMS   int    `json:"at_ms"`
	Fault  struct {
		Kind       string          `json:"kind"`
		Count      int             `json:"count"`
		DurationMS int             `json:"duration_ms"`
		Add        json.RawMessage `json:"add"`
		Prob       float64         `json:"prob"`
	} `json:"fault"`
}

// ChaosOf returns design fault injections in design order.
func ChaosOf(d Design) ([]ChaosSpec, error) {
	var faults []ChaosSpec
	for _, box := range d.Boxes {
		if box.Kind != "chaos" {
			continue
		}
		fault, err := decodeKubeBox[ChaosSpec](box)
		if err != nil {
			return nil, err
		}
		faults = append(faults, *fault)
	}
	return faults, nil
}

func ChaosEngine(d Design) string {
	if len(d.IDsOfKind("chaos")) > 0 {
		return "chaos_mesh"
	}
	return "toxiproxy"
}

// AddonsFor lists the cluster add-ons a design needs in sorted order.
func AddonsFor(d Design) []string {
	out := slices.Clone(addons.DefaultAddons)
	if ChaosEngine(d) == "chaos_mesh" {
		out = append(out, "chaos-mesh")
	}
	for _, box := range d.Boxes {
		switch box.Kind {
		case "postgres":
			if PostgresReplicas(box) > 0 {
				out = append(out, "cloudnative-pg")
			}
		case "service_mesh":
			out = append(out, "ztunnel")
		case "gateway":
			if g, err := decodeKubeBox[GatewaySpec](box); err == nil && g.Tech == "traefik" {
				out = append(out, "traefik")
			}
		case "deployment":
			if r, err := decodeKubeBox[struct {
				Rollout struct {
					Kind string `json:"kind"`
				} `json:"rollout"`
			}](box); err == nil && (r.Rollout.Kind == "canary" || r.Rollout.Kind == "blue_green") {
				out = append(out, "argo-rollouts")
			}
		case "autoscaler":
			if a, err := decodeKubeBox[autoscalerWire](box); err == nil && a.Metric.Kind == "queue_lag" {
				out = append(out, "keda")
			}
		}
	}
	slices.Sort(out)
	return slices.Compact(out)
}

func isKubeKind(kind string) bool {
	switch kind {
	case "cluster", "deployment", "autoscaler", "health_probes", "gateway", "service_mesh", "chaos":
		return true
	default:
		return false
	}
}

// kubeFront checks the front path implemented by the Kubernetes target.
func kubeFront(d Design) error {
	kinds := make(map[string]string, len(d.Boxes))
	for _, box := range d.Boxes {
		kinds[box.ID] = box.Kind
	}
	for _, buyer := range d.IDsOfKind("buyers") {
		entry := d.HTTPNext(buyer)
		first := entry
		// Admission boxes before the load balancer remain part of the front path.
		for range d.Boxes {
			if !IsAdmissionKind(kinds[first]) {
				break
			}
			first = d.HTTPNext(first)
		}
		if kinds[first] != "gateway" && kinds[first] != "load_balancer" {
			return fmt.Errorf("box %s: buyer traffic needs a gateway or load_balancer", buyer)
		}
		if len(d.IDsOfKind("gateway")) != 0 && kinds[entry] != "gateway" {
			return fmt.Errorf("box %s: the gateway must be the Kubernetes entry", buyer)
		}
	}
	for _, box := range d.Boxes {
		if box.Kind != "gateway" && box.Kind != "load_balancer" {
			continue
		}
		var backends int
		for _, link := range d.Links {
			if link.From != box.ID || link.Role != "http" {
				continue
			}
			backends++
			backend := kinds[link.To]
			if backend != "checkout" && (box.Kind != "gateway" || backend != "load_balancer") {
				return fmt.Errorf("box %s: %s cannot route to %s on Kubernetes", box.ID, box.Kind, backend)
			}
		}
		if box.Kind == "gateway" && backends != 1 {
			return fmt.Errorf("box %s: gateway needs exactly one HTTP backend on Kubernetes", box.ID)
		}
	}
	return nil
}

// kubeBox selects one control by kind and, when provided, its attachment.
func kubeBox(d Design, kind, role, target string) (Box, error) {
	var found Box
	for _, box := range d.Boxes {
		if box.Kind != kind || (role != "" && d.linkTarget(box.ID, role) != target) {
			continue
		}
		if found.ID != "" {
			return Box{}, fmt.Errorf("box %s: more than one %s control", box.ID, kind)
		}
		found = box
	}
	return found, nil
}

func decodeKubeBox[T any](box Box) (*T, error) {
	var value T
	if err := json.Unmarshal(box.Raw, &value); err != nil {
		return nil, fmt.Errorf("box %s: %w", box.ID, err)
	}
	return &value, nil
}
