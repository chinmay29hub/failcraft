package faults

import (
	"context"
	"errors"
	"fmt"
	"strconv"

	corev1 "k8s.io/api/core/v1"
	apierrors "k8s.io/apimachinery/pkg/api/errors"
	metav1 "k8s.io/apimachinery/pkg/apis/meta/v1"
	"k8s.io/apimachinery/pkg/types"

	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
)

const (
	cordonLabel  = "dev.failcraft.cordoned"
	prevReplicas = "failcraft.dev/prev-replicas"
	nameLabel    = "app.kubernetes.io/name"
)

// Capabilities says what the target can do; Validate refuses faults beyond it.
type Capabilities struct{ Kube, ChaosMesh bool }

// Caps is what this executor can inject.
func (x *Executor) Caps() Capabilities {
	return Capabilities{Kube: x.Kube != nil, ChaosMesh: x.ChaosMesh}
}

// KubeTargets maps roles to workloads: the Docker targets with their services renamed workloads, plus the
// checkout role.
func KubeTargets(d flashsale.Design, ownStore bool) map[string]Target {
	out := TargetsFor(d, ownStore)
	for r, t := range out {
		t.Workloads, t.Services = t.Services, nil
		out[r] = t
	}
	if ids := d.IDsOfKind("checkout"); len(ids) > 0 {
		out["checkout"] = Target{Workloads: ids}
	}
	return out
}

func selector(workload string) string { return nameLabel + "=" + workload }

func (x *Executor) pods(ctx context.Context, workloads []string) ([]corev1.Pod, error) {
	var out []corev1.Pod
	for _, w := range workloads {
		l, err := x.Kube.Client.CoreV1().Pods(x.Kube.Namespace).List(ctx, metav1.ListOptions{LabelSelector: selector(w)})
		if err != nil {
			return nil, err
		}
		if len(l.Items) == 0 {
			return nil, fmt.Errorf("no pods for %s", w)
		}
		out = append(out, l.Items...)
	}
	return out, nil
}

func (x *Executor) applyKube(ctx context.Context, f Fault) (revertFn, string, error) {
	t := x.Targets[f.Role]
	cs, ns := x.Kube.Client, x.Kube.Namespace
	switch f.Kind {
	case "kill", "restart":
		pods, err := x.pods(ctx, t.Workloads)
		if err != nil {
			return nil, "", err
		}
		opts := metav1.DeleteOptions{}
		if f.Kind == "kill" {
			opts.GracePeriodSeconds = new(int64)
		}
		var errs []error
		for _, p := range pods {
			errs = append(errs, cs.CoreV1().Pods(ns).Delete(ctx, p.Name, opts))
		}
		return nil, "", errors.Join(errs...)
	case "deploy":
		var errs []error
		for _, w := range t.Workloads {
			errs = append(errs, x.Kube.Redeploy(ctx, w))
		}
		return nil, "", errors.Join(errs...)
	case "scale":
		// shortcut: an HPA on the same workload can fight a scale fault; reverts restore the pre-fault count
		undo := func(ctx context.Context) error { return x.restoreScale(ctx, t.Workloads) }
		for _, w := range t.Workloads {
			if err := x.scale(ctx, w, int32(*f.Replicas)); err != nil { //nolint:gosec // validated 0..100
				return nil, "", errors.Join(err, undo(context.WithoutCancel(ctx)))
			}
		}
		return undo, "scale_end", nil
	case "cordon":
		pods, err := x.pods(ctx, t.Workloads)
		if err != nil {
			return nil, "", err
		}
		var nodes []string
		for _, p := range pods {
			if n := p.Spec.NodeName; n != "" && !contains(nodes, n) {
				nodes = append(nodes, n)
			}
		}
		undo := func(ctx context.Context) error { return x.uncordon(ctx, nodes) }
		for _, n := range nodes {
			if err := x.patchNode(ctx, n, `{"metadata":{"labels":{"`+cordonLabel+`":"`+x.Sim+`"}},"spec":{"unschedulable":true}}`); err != nil {
				return nil, "", errors.Join(err, undo(context.WithoutCancel(ctx)))
			}
		}
		return undo, "uncordon", nil
	case "rollout":
		return x.startRollout(ctx, f)
	case "chaos":
		return x.designChaos(ctx, f)
	default: // pause, loss, partition
		return x.apiChaos(ctx, f)
	}
}

func contains(s []string, v string) bool {
	for _, x := range s {
		if x == v {
			return true
		}
	}
	return false
}

func (x *Executor) patchNode(ctx context.Context, node, patch string) error {
	_, err := x.Kube.Client.CoreV1().Nodes().Patch(ctx, node, types.MergePatchType, []byte(patch), metav1.PatchOptions{})
	return err
}

func (x *Executor) uncordon(ctx context.Context, nodes []string) error {
	var errs []error
	for _, n := range nodes {
		errs = append(errs, x.patchNode(ctx, n, `{"metadata":{"labels":{"`+cordonLabel+`":null}},"spec":{"unschedulable":false}}`))
	}
	return errors.Join(errs...)
}

// scalable is a Deployment or StatefulSet seen through what a scale fault needs.
type scalable struct {
	annotations map[string]string
	replicas    int32
	patch       func(ctx context.Context, body string) error
}

func (x *Executor) workload(ctx context.Context, name string) (scalable, error) {
	apps, ns := x.Kube.Client.AppsV1(), x.Kube.Namespace
	count := func(p *int32) int32 {
		if p == nil {
			return 1
		}
		return *p
	}
	d, err := apps.Deployments(ns).Get(ctx, name, metav1.GetOptions{})
	if err == nil {
		return scalable{d.Annotations, count(d.Spec.Replicas), func(ctx context.Context, b string) error {
			_, err := apps.Deployments(ns).Patch(ctx, name, types.MergePatchType, []byte(b), metav1.PatchOptions{})
			return err
		}}, nil
	}
	if !apierrors.IsNotFound(err) {
		return scalable{}, err
	}
	s, err := apps.StatefulSets(ns).Get(ctx, name, metav1.GetOptions{})
	if err != nil {
		return scalable{}, fmt.Errorf("workload %s: %w", name, err) // wraps NotFound
	}
	return scalable{s.Annotations, count(s.Spec.Replicas), func(ctx context.Context, b string) error {
		_, err := apps.StatefulSets(ns).Patch(ctx, name, types.MergePatchType, []byte(b), metav1.PatchOptions{})
		return err
	}}, nil
}

// scale sets the replica count and remembers the count before the first scale in an annotation, so a revert (or
// a Cleanup after a killed CLI) can restore it.
func (x *Executor) scale(ctx context.Context, name string, n int32) error {
	w, err := x.workload(ctx, name)
	if err != nil {
		return err
	}
	prev, ok := w.annotations[prevReplicas]
	if !ok {
		prev = strconv.Itoa(int(w.replicas))
	}
	return w.patch(ctx, fmt.Sprintf(`{"metadata":{"annotations":{%q:%q}},"spec":{"replicas":%d}}`, prevReplicas, prev, n))
}

func (x *Executor) restoreScale(ctx context.Context, names []string) error {
	var errs []error
	for _, name := range names {
		w, err := x.workload(ctx, name)
		if apierrors.IsNotFound(err) { // not a workload of this stack, or gone
			continue
		}
		if err != nil {
			errs = append(errs, err)
			continue
		}
		prev, ok := w.annotations[prevReplicas]
		if !ok {
			continue
		}
		n, err := strconv.Atoi(prev)
		if err != nil {
			errs = append(errs, fmt.Errorf("workload %s: %s %q: %w", name, prevReplicas, prev, err))
			continue
		}
		errs = append(errs, w.patch(ctx, fmt.Sprintf(`{"metadata":{"annotations":{%q:null}},"spec":{"replicas":%d}}`, prevReplicas, n)))
	}
	return errors.Join(errs...)
}

// cleanupKube deletes this sim's Chaos Mesh objects, uncordons the nodes it cordoned and restores every scale.
func (x *Executor) cleanupKube(ctx context.Context) error {
	errs := []error{x.deleteChaos(ctx)}
	var all []string
	for _, t := range x.Targets {
		for _, w := range t.Workloads {
			if !contains(all, w) {
				all = append(all, w)
			}
		}
	}
	errs = append(errs, x.restoreScale(ctx, all), x.stableBuild(ctx, x.Targets["checkout"].Workloads)) // a checkout that is no Rollout is skipped
	nodes, err := x.Kube.Client.CoreV1().Nodes().List(ctx, metav1.ListOptions{LabelSelector: cordonLabel})
	if err != nil {
		return errors.Join(append(errs, err)...)
	}
	var names []string
	for _, n := range nodes.Items {
		names = append(names, n.Name)
	}
	return errors.Join(append(errs, x.uncordon(ctx, names))...)
}

// PrimarySelector picks the pod that is the primary of a CloudNativePG Cluster.
func PrimarySelector(cluster string) string {
	return "cnpg.io/cluster=" + cluster + ",cnpg.io/instanceRole=primary"
}

// failoverCNPG deletes the primary at once; the operator promotes a replica and the -rw Service follows it.
func (x *Executor) failoverCNPG(ctx context.Context, cluster string) (revertFn, string, error) {
	pods := x.Kube.Client.CoreV1().Pods(x.Kube.Namespace)
	l, err := pods.List(ctx, metav1.ListOptions{LabelSelector: PrimarySelector(cluster)})
	if err != nil {
		return nil, "", err
	}
	if len(l.Items) == 0 {
		return nil, "", fmt.Errorf("cluster %s has no primary pod", cluster)
	}
	return nil, "", pods.Delete(ctx, l.Items[0].Name, metav1.DeleteOptions{GracePeriodSeconds: new(int64)})
}

// FromRollouts turns the design's Argo rollouts (canary and blue_green on a checkout) into faults of the timeline.
// A rollout whose abort is not after its start never serves, so it is dropped.
func FromRollouts(d flashsale.Design) ([]Fault, error) {
	var fs []Fault
	for _, id := range d.IDsOfKind("checkout") {
		k, err := flashsale.KubeOf(d, id)
		if err != nil {
			return nil, err
		}
		r := k.Rollout
		if r.Kind != "canary" && r.Kind != "blue_green" {
			continue
		}
		f := Fault{AtMS: uint64(max(r.AtMS, 0)), Role: "checkout", Kind: "rollout", rolloutWorkload: id, //nolint:gosec // clamped
			badRate: strconv.FormatFloat(r.ErrorRate, 'f', -1, 64)}
		if r.AbortAtMS != nil {
			if *r.AbortAtMS <= r.AtMS {
				continue
			}
			f.DurationMS = uint64(*r.AbortAtMS - r.AtMS) //nolint:gosec // checked above
		}
		fs = append(fs, f)
	}
	return fs, nil
}

// startRollout rolls the Rollouts to the new build; a revert (at the abort) rolls them back to the stable one.
// Argo Rollouts has no kubectl-free "abort" that also works after promotion, so the abort is a rollback by template:
// the stable ReplicaSet matches again and Argo fast-tracks to it, skipping the steps.
func (x *Executor) startRollout(ctx context.Context, f Fault) (revertFn, string, error) {
	undo := func(ctx context.Context) error { return x.stableBuild(ctx, []string{f.rolloutWorkload}) }
	if err := x.Kube.SetBadRelease(ctx, f.rolloutWorkload, f.badRate); err != nil {
		return nil, "", err
	}
	if f.DurationMS == 0 {
		return nil, "", nil // no abort: Cleanup rolls back after the run
	}
	return undo, "rollout_abort", nil
}

func (x *Executor) stableBuild(ctx context.Context, workloads []string) error {
	if x.Kube.Dynamic == nil {
		return nil
	}
	var errs []error
	for _, w := range workloads {
		if err := x.Kube.SetBadRelease(ctx, w, ""); err != nil && !apierrors.IsNotFound(err) {
			errs = append(errs, err)
		}
	}
	return errors.Join(errs...)
}
