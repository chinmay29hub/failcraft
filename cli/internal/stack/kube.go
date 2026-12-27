package stack

// BadReleaseAnnotation on a Rollout's pod template makes a new build: checkout reads it as FAILCRAFT_BAD_RELEASE
// (through the downward API), the share of its requests it fails.
const BadReleaseAnnotation = "failcraft.dev/bad-release"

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
	Steps             []RolloutStep // canary, in order
	ErrorRate         float64       // canary and blue_green: the share of the new build's requests that fail
	AbortAtMS         *int          // canary and blue_green: roll back from this time on
	AutoPromotionMS   *int          // blue_green: promote this long after the rollout starts; nil waits for a manual promotion
}

// RolloutStep is one canary step: Kind "set_weight" shifts WeightPct of the traffic; "pause" holds for PauseMS,
// or until a manual promotion when PauseMS is 0.
type RolloutStep struct {
	Kind               string
	WeightPct, PauseMS int
}

type Termination struct {
	PreStopMS     int
	GraceMS       int
	EndpointLagMS int
}

type KEDATrigger struct {
	Queue                  string // RabbitMQ queue the worker consumes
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
