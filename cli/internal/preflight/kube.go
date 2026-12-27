package preflight

import (
	"context"
	"fmt"
	"slices"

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
	all := append(slices.Clone(svcs), stack.Service{Name: "kind nodes (" + f.Profile + ")", MemEstimateMiB: nodes})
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
		r.Items = append(r.Items, Item{Level: Refuse, Check: "mesh", Detail: "the service mesh needs --profile full (≈10–14 GB)", Hint: "re-run with --profile full"})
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
	if nodes, err := c.Client.CoreV1().Nodes().List(ctx, metav1.ListOptions{}); err == nil {
		for _, n := range nodes.Items {
			f.AllocatableMiB += n.Status.Allocatable.Memory().Value() >> 20
		}
	}
	if c.Dynamic != nil {
		if _, err := c.Dynamic.Resource(gatewayClasses).List(ctx, metav1.ListOptions{Limit: 1}); err == nil {
			f.GatewayAPI = true
		}
	}
	return f
}

// EvaluateCluster refuses when the running cluster cannot host what the design needs.
func EvaluateCluster(f ClusterFacts, needMiB int, needMetrics, needGateway bool) Report {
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
	return r
}
