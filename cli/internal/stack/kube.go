package stack

// KubeWorkload carries settings from an attached deployment control.
type KubeWorkload struct {
	DeploymentID string
	Requests     Resources
	Limits       Resources
	Probes       *Probes
	Rollout      Rollout
	Termination  Termination
	Autoscale    *Autoscale
}

// CPUAutoscaling requires a modeled request for the HPA's utilization denominator.
func (w *KubeWorkload) CPUAutoscaling() bool {
	return w != nil && w.Autoscale != nil && w.Autoscale.Kind == "hpa" && w.Requests.CPUMilli > 0
}

// Resources holds explicit Kubernetes requests or limits. Zero leaves a value unset.
type Resources struct {
	CPUMilli int
	MemMiB   int
}

type Probe struct {
	Path             string
	Port             int32
	InitialDelayMS   int
	PeriodMS         int
	TimeoutMS        int
	FailureThreshold int
}

type Probes struct {
	Liveness  *Probe
	Readiness *Probe
	Startup   *Probe
}

type Rollout struct {
	Kind              string
	AtMS              int
	MaxSurgePct       int
	MaxUnavailablePct int
	SetReplicas       *int
}

type Termination struct {
	PreStopMS     int
	GraceMS       int
	EndpointLagMS int
}

type KEDATrigger struct {
	LagThreshold           int
	ActivationLagThreshold int
	AllowIdle              bool
	PollingIntervalMS      int
	CooldownMS             int
}

type Autoscale struct {
	ID                string
	Kind              string
	Min               int
	Max               int
	CPUTargetPct      int
	CPUSource         string
	ScaleDownWindowMS int
	KEDA              *KEDATrigger
}
