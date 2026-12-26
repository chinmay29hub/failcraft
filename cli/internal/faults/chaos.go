package faults

import (
	"context"
	"errors"
	"fmt"
	"strconv"
	"strings"
	"sync/atomic"

	apierrors "k8s.io/apimachinery/pkg/api/errors"
	metav1 "k8s.io/apimachinery/pkg/apis/meta/v1"
	"k8s.io/apimachinery/pkg/apis/meta/v1/unstructured"
	"k8s.io/apimachinery/pkg/runtime/schema"

	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
	"github.com/chinmay29hub/failcraft/cli/internal/kube/render"
)

const simLabel = "dev.failcraft.sim"

var chaosSeq atomic.Uint64 // names stay unique across executor copies

func chaosGVR(kind string) schema.GroupVersionResource {
	return schema.GroupVersionResource{Group: "chaos-mesh.org", Version: "v1alpha1", Resource: strings.ToLower(kind)}
}

var chaosKinds = []string{"PodChaos", "NetworkChaos"}

func (x *Executor) chaosName(kind, role, workload string) string {
	return fmt.Sprintf("fc-%s-%s-%d", strings.ToLower(strings.TrimSuffix(kind, "Chaos")), strings.ReplaceAll(role+"-"+workload, "_", "-"), chaosSeq.Add(1))
}

// create stores one Chaos Mesh object and returns the revert that deletes everything created so far.
func (x *Executor) createChaos(ctx context.Context, objs []unstructured.Unstructured) (revertFn, error) {
	var made []unstructured.Unstructured
	undo := func(ctx context.Context) error {
		var errs []error
		for _, o := range made {
			err := x.Kube.Dynamic.Resource(chaosGVR(o.GetKind())).Namespace(x.Kube.Namespace).Delete(ctx, o.GetName(), metav1.DeleteOptions{})
			if !apierrors.IsNotFound(err) {
				errs = append(errs, err)
			}
		}
		return errors.Join(errs...)
	}
	for _, o := range objs {
		if _, err := x.Kube.Dynamic.Resource(chaosGVR(o.GetKind())).Namespace(x.Kube.Namespace).Create(ctx, &o, metav1.CreateOptions{}); err != nil {
			return nil, errors.Join(err, undo(context.WithoutCancel(ctx)))
		}
		made = append(made, o)
	}
	return undo, nil
}

func (x *Executor) deleteChaos(ctx context.Context) error {
	var errs []error
	for _, k := range chaosKinds {
		r := x.Kube.Dynamic.Resource(chaosGVR(k)).Namespace(x.Kube.Namespace)
		l, err := r.List(ctx, metav1.ListOptions{LabelSelector: simLabel})
		if apierrors.IsNotFound(err) { // Chaos Mesh is not installed
			continue
		}
		if err != nil {
			errs = append(errs, err)
			continue
		}
		for _, o := range l.Items {
			if err := r.Delete(ctx, o.GetName(), metav1.DeleteOptions{}); !apierrors.IsNotFound(err) {
				errs = append(errs, err)
			}
		}
	}
	return errors.Join(errs...)
}

func (x *Executor) chaosObject(kind, role, workload string, spec map[string]any) unstructured.Unstructured {
	return unstructured.Unstructured{Object: map[string]any{
		"apiVersion": "chaos-mesh.org/v1alpha1", "kind": kind,
		"metadata": map[string]any{"name": x.chaosName(kind, role, workload), "namespace": x.Kube.Namespace, "labels": map[string]any{simLabel: x.Sim}},
		"spec":     spec,
	}}
}

func (x *Executor) podSelector(workload string) map[string]any {
	return map[string]any{"namespaces": []any{x.Kube.Namespace}, "labelSelectors": map[string]any{nameLabel: workload}}
}

// apiChaos injects pause, loss and partition as Chaos Mesh objects, one per workload of the role.
func (x *Executor) apiChaos(ctx context.Context, f Fault) (revertFn, string, error) {
	var objs []unstructured.Unstructured
	dur := strconv.FormatUint(f.DurationMS, 10) + "ms"
	for _, w := range x.Targets[f.Role].Workloads {
		spec := map[string]any{"mode": "all", "selector": x.podSelector(w), "duration": dur}
		kind := "NetworkChaos"
		switch f.Kind {
		case "pause":
			kind, spec["action"] = "PodChaos", "pod-failure"
		case "loss":
			spec["action"], spec["loss"] = "loss", map[string]any{"loss": strconv.FormatUint(uint64(f.LossPct), 10)}
		case "partition":
			spec["action"], spec["direction"] = "partition", "both"
			spec["target"] = map[string]any{"mode": "all", "selector": x.podSelector(x.Targets["checkout"].Workloads[0])}
		}
		objs = append(objs, x.chaosObject(kind, f.Role, w, spec))
	}
	undo, err := x.createChaos(ctx, objs)
	return undo, "chaos_end", err
}

// designChaos injects one chaos box of the design. A partition cuts the target off from the first checkout.
func (x *Executor) designChaos(ctx context.Context, f Fault) (revertFn, string, error) {
	var objs []unstructured.Unstructured
	for _, w := range x.Targets[f.Role].Workloads {
		m, err := render.Chaos(x.Kube.Namespace, x.Sim, x.chaosName("DesignChaos", f.Role, w), w, x.peer(), *f.chaos)
		if err != nil {
			return nil, "", err
		}
		objs = append(objs, unstructured.Unstructured{Object: m.Obj.(map[string]any)})
	}
	undo, err := x.createChaos(ctx, objs)
	if f.DurationMS == 0 { // pod-kill: nothing to take away
		return nil, "", err
	}
	return undo, "chaos_end", err
}

func (x *Executor) peer() string {
	if w := x.Targets["checkout"].Workloads; len(w) > 0 {
		return w[0]
	}
	return ""
}

// FromChaos turns the design's chaos boxes into faults of the timeline.
func FromChaos(cs []flashsale.ChaosSpec) []Fault {
	fs := make([]Fault, 0, len(cs))
	for _, c := range cs {
		fs = append(fs, Fault{AtMS: uint64(max(c.AtMS, 0)), Role: c.Target, Kind: "chaos", DurationMS: uint64(max(c.Fault.DurationMS, 0)), chaos: &c}) //nolint:gosec // clamped
	}
	return fs
}
