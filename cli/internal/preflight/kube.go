package preflight

import (
	"context"
	"fmt"
	"slices"
	"time"

	corev1 "k8s.io/api/core/v1"
	metav1 "k8s.io/apimachinery/pkg/apis/meta/v1"
	"k8s.io/apimachinery/pkg/runtime/schema"

	"github.com/chinmay29hub/failcraft/cli/internal/images"
	"github.com/chinmay29hub/failcraft/cli/internal/kube"
	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

// Estimates for the kind node containers (research: a 3-node kind cluster takes about 1–1.5 GB).
const (
	LeanNodesMiB = 700
	FullNodesMiB = 1500
)

// KubeFacts is the Docker side of a Kubernetes run. Task 8 supplies the cgroup version.
type KubeFacts struct {
	Docker        Facts
	CgroupVersion string
	Profile       string // "lean" | "full"
	Mesh          bool
}

// EvaluateKube applies the Docker rules with the kind nodes and add-ons counted as services (so the memory
// rule and its numbers apply), without the Compose check, plus the mesh and cgroup rules.
func EvaluateKube(f KubeFacts, svcs []stack.Service, imgs images.Table, addonMiB map[string]int) Report {
	nodes := LeanNodesMiB
	if f.Profile != "lean" {
		nodes = FullNodesMiB
	}
	all := slices.Clone(svcs)
	for i := range all { // every pod is a container
		all[i].MemEstimateMiB *= all[i].StartReplicas()
	}
	all = append(all, stack.Service{Name: "kind nodes (" + f.Profile + ")", MemEstimateMiB: nodes})
	names := make([]string, 0, len(addonMiB))
	for n := range addonMiB {
		names = append(names, n)
	}
	slices.Sort(names)
	for _, n := range names {
		all = append(all, stack.Service{Name: "add-on " + n, MemEstimateMiB: addonMiB[n]})
	}
	d := f.Docker
	d.NoCompose = true
	r := Evaluate(d, all, imgs)
	if f.Mesh && f.Profile == "lean" {
		r.Items = append(r.Items, Item{Level: Refuse, Check: "mesh", Detail: "the service mesh needs --profile full (3 nodes)", Hint: "re-run with --profile full"})
	}
	if f.CgroupVersion != "2" {
		r.Items = append(r.Items, Item{Level: Warn, Check: "cgroup", Detail: fmt.Sprintf("cgroup v%s: kind add-ons expect cgroup v2", f.CgroupVersion)})
	}
	return r
}

type ClusterFacts struct {
	MetricsAPI          bool
	DefaultStorageClass string
	AllocatableMiB      int64
	AllocatableMilliCPU int64 // the nodes' allocatable CPU
	RequestedMilliCPU   int64 // CPU already requested by pods outside the design's namespace (system and add-ons)
	GatewayAPI          bool
}

var gatewayClasses = schema.GroupVersionResource{Group: "gateway.networking.k8s.io", Version: "v1", Resource: "gatewayclasses"}

// GatherCluster reads the facts best effort: a failed read leaves its field zero, which EvaluateCluster refuses
// only for what the design needs.
func GatherCluster(ctx context.Context, c *kube.Cluster) ClusterFacts {
	var f ClusterFacts
	if _, err := c.Client.Discovery().ServerResourcesForGroupVersion("metrics.k8s.io/v1beta1"); err == nil {
		f.MetricsAPI = true
	}
	if scs, err := c.Client.StorageV1().StorageClasses().List(ctx, metav1.ListOptions{}); err == nil {
		for _, sc := range scs.Items {
			if sc.Annotations["storageclass.kubernetes.io/is-default-class"] == "true" {
				f.DefaultStorageClass = sc.Name
				break
			}
		}
	}
	usable := map[string]bool{}
	if nodes, err := c.Client.CoreV1().Nodes().List(ctx, metav1.ListOptions{}); err == nil {
		for _, n := range nodes.Items {
			if !takesDesignPods(n) {
				continue
			}
			usable[n.Name] = true
			f.AllocatableMiB += n.Status.Allocatable.Memory().Value() >> 20
			f.AllocatableMilliCPU += n.Status.Allocatable.Cpu().MilliValue()
		}
	}
	if pods, err := c.Client.CoreV1().Pods("").List(ctx, metav1.ListOptions{}); err == nil {
		for _, p := range pods.Items {
			// The design's own pods (and its gateway's proxy) are replaced by this up.
			if p.Namespace == c.Namespace || p.Labels["gateway.envoyproxy.io/owning-gateway-namespace"] == c.Namespace ||
				p.Status.Phase == corev1.PodSucceeded || p.Status.Phase == corev1.PodFailed ||
				p.Spec.NodeName != "" && !usable[p.Spec.NodeName] {
				continue
			}
			for _, ct := range p.Spec.Containers {
				f.RequestedMilliCPU += ct.Resources.Requests.Cpu().MilliValue()
			}
		}
	}
	if c.Dynamic != nil {
		if _, err := c.Dynamic.Resource(gatewayClasses).List(ctx, metav1.ListOptions{Limit: 1}); err == nil {
			f.GatewayAPI = true
		}
	}
	return f
}

// takesDesignPods reports whether the design's pods, which carry no tolerations, can land on the node: kind
// keeps the control plane's NoSchedule taint when the cluster has workers.
func takesDesignPods(n corev1.Node) bool {
	return !n.Spec.Unschedulable && !slices.ContainsFunc(n.Spec.Taints, func(t corev1.Taint) bool {
		return t.Effect == corev1.TaintEffectNoSchedule || t.Effect == corev1.TaintEffectNoExecute
	})
}

// WaitMetricsAPI waits up to timeout for the metrics API: metrics-server registers it a while
// after its pod is ready, longer on a 3-node cluster, so a check right after the install can miss it.
func WaitMetricsAPI(ctx context.Context, c *kube.Cluster, timeout time.Duration) bool {
	ctx, cancel := context.WithTimeout(ctx, timeout)
	defer cancel()
	for {
		if _, err := c.Client.Discovery().ServerResourcesForGroupVersion("metrics.k8s.io/v1beta1"); err == nil {
			return true
		}
		select {
		case <-ctx.Done():
			return false
		case <-time.After(2 * time.Second):
		}
	}
}

// EvaluateCluster refuses when the running cluster cannot host what the design needs.
func EvaluateCluster(f ClusterFacts, needMiB, needCPUMilli int, needMetrics, needGateway bool) Report {
	var r Report
	add := func(level Level, check, detail, hint string) {
		r.Items = append(r.Items, Item{Level: level, Check: check, Detail: detail, Hint: hint})
	}
	if f.DefaultStorageClass == "" {
		add(Refuse, "storage class", "the cluster has no default StorageClass", `kind's "standard" class is missing: failcraft down --purge`)
	} else {
		add(OK, "storage class", f.DefaultStorageClass, "")
	}
	switch {
	case !needMetrics:
	case f.MetricsAPI:
		add(OK, "metrics api", "metrics.k8s.io/v1beta1", "")
	default:
		add(Refuse, "metrics api", "the cluster has no metrics API", "the metrics-server add-on is not ready: failcraft down --purge, then up")
	}
	switch {
	case !needGateway:
	case f.GatewayAPI:
		add(OK, "gateway api", "GatewayClass API is served", "")
	default:
		add(Refuse, "gateway api", "the GatewayClass API is unavailable", "the gateway add-on is not ready: failcraft down --purge, then up")
	}
	if f.AllocatableMiB < int64(needMiB) {
		add(Refuse, "node memory", fmt.Sprintf("needs about %d MiB, the nodes allocate %d MiB", needMiB, f.AllocatableMiB), "raise Docker's memory limit and recreate the cluster: failcraft down --purge")
	} else {
		add(OK, "node memory", fmt.Sprintf("needs about %d MiB, the nodes allocate %d MiB", needMiB, f.AllocatableMiB), "")
	}
	// Kubernetes leaves a pod that does not fit Pending, so without this check up would wait and then time out.
	if free := f.AllocatableMilliCPU - f.RequestedMilliCPU; f.AllocatableMilliCPU > 0 {
		detail := fmt.Sprintf("the pods request %.1f CPUs, the nodes have %.1f of %.1f free", float64(needCPUMilli)/1000, float64(free)/1000, float64(f.AllocatableMilliCPU)/1000)
		if free < int64(needCPUMilli) {
			add(Refuse, "node cpu", detail, "add nodes: failcraft down --purge, then up with --profile full (2 workers)")
		} else {
			add(OK, "node cpu", detail, "")
		}
	}
	return r
}
