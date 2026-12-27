package kube

import (
	"context"
	"errors"
	"fmt"
	"io"
	"net/http"
	"slices"
	"strings"
	"sync"
	"time"

	"encoding/json"

	corev1 "k8s.io/api/core/v1"
	apierrors "k8s.io/apimachinery/pkg/api/errors"
	metav1 "k8s.io/apimachinery/pkg/apis/meta/v1"
	"k8s.io/apimachinery/pkg/apis/meta/v1/unstructured"
	"k8s.io/apimachinery/pkg/runtime/schema"
	"k8s.io/apimachinery/pkg/types"
	"k8s.io/client-go/tools/portforward"
	"k8s.io/client-go/transport/spdy"

	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

// ReadyPods lists the Running, Ready pods matching selector that are not being deleted, sorted by name.
func (c *Cluster) ReadyPods(ctx context.Context, selector string) ([]string, error) {
	pods, err := c.Client.CoreV1().Pods(c.Namespace).List(ctx, metav1.ListOptions{LabelSelector: selector})
	if err != nil {
		return nil, err
	}
	var names []string
	for _, p := range pods.Items {
		if p.Status.Phase == corev1.PodRunning && p.DeletionTimestamp == nil && podReady(&p) {
			names = append(names, p.Name)
		}
	}
	slices.Sort(names)
	return names, nil
}

func podReady(p *corev1.Pod) bool {
	for _, c := range p.Status.Conditions {
		if c.Type == corev1.PodReady {
			return c.Status == corev1.ConditionTrue
		}
	}
	return false
}

// WaitReady polls every second until each named workload (default: every Deployment and StatefulSet in the
// namespace) has observed its generation and has all replicas ready.
func (c *Cluster) WaitReady(ctx context.Context, timeout time.Duration, progress io.Writer, workloads ...string) error {
	if progress == nil {
		progress = io.Discard
	}
	ctx, cancel := context.WithTimeout(ctx, timeout)
	defer cancel()
	tick := time.NewTicker(time.Second)
	defer tick.Stop()
	var last string
	for {
		pending, err := c.pending(ctx, workloads)
		if err == nil && len(pending) == 0 {
			return nil
		}
		if err != nil && ctx.Err() == nil {
			return err
		}
		if now := strings.Join(pending, ", "); now != "" {
			if now != last {
				_, _ = fmt.Fprintf(progress, "waiting for %s\n", now)
			}
			last = now
		}
		select {
		case <-ctx.Done():
			return fmt.Errorf("not ready after %v: %s", timeout, last)
		case <-tick.C:
		}
	}
}

// pending lists the workloads that are not ready yet, as "deployment/checkout 1/3".
func (c *Cluster) pending(ctx context.Context, names []string) ([]string, error) {
	apps := c.Client.AppsV1()
	var out []string
	add := func(kind, name string, gen, observed int64, want *int32, ready int32) {
		n := int32(1)
		if want != nil {
			n = *want
		}
		if observed < gen || ready != n {
			out = append(out, fmt.Sprintf("%s/%s %d/%d", kind, name, ready, n))
		}
	}
	addDyn := func(k dynKind, r unstructured.Unstructured) {
		want, ok, _ := unstructured.NestedInt64(r.Object, "spec", k.want)
		if !ok {
			want = 1
		}
		ready, _, _ := unstructured.NestedInt64(r.Object, "status", k.ready)
		if ready != want {
			out = append(out, fmt.Sprintf("%s/%s %d/%d", k.label, r.GetName(), ready, want))
		}
	}
	if len(names) == 0 {
		ds, err := apps.Deployments(c.Namespace).List(ctx, metav1.ListOptions{})
		if err != nil {
			return nil, err
		}
		for _, d := range ds.Items {
			add("deployment", d.Name, d.Generation, d.Status.ObservedGeneration, d.Spec.Replicas, d.Status.ReadyReplicas)
		}
		ss, err := apps.StatefulSets(c.Namespace).List(ctx, metav1.ListOptions{})
		if err != nil {
			return nil, err
		}
		for _, s := range ss.Items {
			add("statefulset", s.Name, s.Generation, s.Status.ObservedGeneration, s.Spec.Replicas, s.Status.ReadyReplicas)
		}
		for _, k := range dynKinds {
			rs, err := c.dynList(ctx, k.gvr)
			if err != nil {
				return nil, err
			}
			for _, r := range rs {
				addDyn(k, r)
			}
		}
		return out, nil
	}
	for _, name := range names {
		d, err := apps.Deployments(c.Namespace).Get(ctx, name, metav1.GetOptions{})
		if err == nil {
			add("deployment", d.Name, d.Generation, d.Status.ObservedGeneration, d.Spec.Replicas, d.Status.ReadyReplicas)
			continue
		}
		if !apierrors.IsNotFound(err) {
			return nil, err
		}
		s, err := apps.StatefulSets(c.Namespace).Get(ctx, name, metav1.GetOptions{})
		switch {
		case err == nil:
			add("statefulset", s.Name, s.Generation, s.Status.ObservedGeneration, s.Spec.Replicas, s.Status.ReadyReplicas)
		case !apierrors.IsNotFound(err):
			return nil, err
		default:
			found := false
			for _, k := range dynKinds {
				r, err := c.dynGet(ctx, k.gvr, name)
				if err == nil {
					addDyn(k, *r)
					found = true
					break
				}
				if !apierrors.IsNotFound(err) {
					return nil, err
				}
			}
			if !found {
				out = append(out, name+" (not found)")
			}
		}
	}
	return out, nil
}

// PortForward forwards 127.0.0.1:<free port> to pod's port over SPDY until stop is called.
func (c *Cluster) PortForward(ctx context.Context, pod string, port int) (hostport string, stop func(), err error) {
	transport, upgrader, err := spdy.RoundTripperFor(c.REST)
	if err != nil {
		return "", nil, err
	}
	u := c.Client.CoreV1().RESTClient().Post().Resource("pods").Namespace(c.Namespace).Name(pod).SubResource("portforward").URL()
	dialer := spdy.NewDialer(upgrader, &http.Client{Transport: transport}, http.MethodPost, u)
	stopCh, ready := make(chan struct{}), make(chan struct{})
	pf, err := portforward.NewOnAddresses(dialer, []string{"127.0.0.1"}, []string{fmt.Sprintf("0:%d", port)}, stopCh, ready, io.Discard, io.Discard)
	if err != nil {
		return "", nil, err
	}
	done := make(chan error, 1)
	go func() { done <- pf.ForwardPorts() }()
	stop = sync.OnceFunc(func() { close(stopCh) })
	select {
	case <-ready:
	case err := <-done:
		stop()
		return "", nil, fmt.Errorf("port-forward to %s:%d: %w", pod, port, err)
	case <-ctx.Done():
		stop()
		return "", nil, ctx.Err()
	}
	ports, err := pf.GetPorts()
	if err != nil || len(ports) == 0 {
		stop()
		return "", nil, fmt.Errorf("port-forward to %s:%d: no local port (%w)", pod, port, err)
	}
	return fmt.Sprintf("127.0.0.1:%d", ports[0].Local), stop, nil
}

var (
	rolloutGVR = schema.GroupVersionResource{Group: "argoproj.io", Version: "v1alpha1", Resource: "rollouts"}
	cnpgGVR    = schema.GroupVersionResource{Group: "postgresql.cnpg.io", Version: "v1", Resource: "clusters"}
	redeployAt = "failcraft.dev/redeploy"
)

// dynKind is a custom workload WaitReady covers: its ready count against its wanted count.
type dynKind struct {
	label, want, ready string
	gvr                schema.GroupVersionResource
}

var dynKinds = []dynKind{
	{"rollout", "replicas", "readyReplicas", rolloutGVR},
	{"cluster", "instances", "readyInstances", cnpgGVR},
}

// dynList lists the namespace's objects of a custom resource; none when its CRD is not served or there is no
// dynamic client.
func (c *Cluster) dynList(ctx context.Context, gvr schema.GroupVersionResource) ([]unstructured.Unstructured, error) {
	if c.Dynamic == nil {
		return nil, nil
	}
	l, err := c.Dynamic.Resource(gvr).Namespace(c.Namespace).List(ctx, metav1.ListOptions{})
	if apierrors.IsNotFound(err) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	return l.Items, nil
}

func (c *Cluster) dynGet(ctx context.Context, gvr schema.GroupVersionResource, name string) (*unstructured.Unstructured, error) {
	if c.Dynamic == nil {
		return nil, apierrors.NewNotFound(gvr.GroupResource(), name)
	}
	return c.Dynamic.Resource(gvr).Namespace(c.Namespace).Get(ctx, name, metav1.GetOptions{})
}

// Redeploy rolls the workload's pods by merge-patching a new annotation into its pod template: the Deployment,
// or else the Argo Rollout, of that name.
func (c *Cluster) Redeploy(ctx context.Context, workload string) error {
	patch, err := json.Marshal(map[string]any{"spec": map[string]any{"template": map[string]any{"metadata": map[string]any{
		"annotations": map[string]string{redeployAt: time.Now().UTC().Format(time.RFC3339Nano)}}}}})
	if err != nil {
		return err
	}
	_, err = c.Client.AppsV1().Deployments(c.Namespace).Patch(ctx, workload, types.MergePatchType, patch, metav1.PatchOptions{})
	if !apierrors.IsNotFound(err) {
		return err
	}
	if c.Dynamic != nil {
		_, err = c.Dynamic.Resource(rolloutGVR).Namespace(c.Namespace).Patch(ctx, workload, types.MergePatchType, patch, metav1.PatchOptions{})
		if !apierrors.IsNotFound(err) {
			return err
		}
	}
	return fmt.Errorf("redeploy: no deployment or rollout named %q", workload)
}

// SetBadRelease starts a new build of the Argo Rollout: its pod template gets the bad-release annotation, the share
// of requests (as text, "0.3") the new pods fail. An empty rate removes it, which rolls back to the stable build.
func (c *Cluster) SetBadRelease(ctx context.Context, rollout, rate string) error {
	if c.Dynamic == nil {
		return errors.New("rollout: Argo Rollouts client is unavailable")
	}
	var v any
	if rate != "" {
		v = rate
	}
	patch, err := json.Marshal(map[string]any{"spec": map[string]any{"template": map[string]any{"metadata": map[string]any{
		"annotations": map[string]any{stack.BadReleaseAnnotation: v}}}}})
	if err != nil {
		return err
	}
	if _, err = c.Dynamic.Resource(rolloutGVR).Namespace(c.Namespace).Patch(ctx, rollout, types.MergePatchType, patch, metav1.PatchOptions{}); err != nil {
		return fmt.Errorf("rollout %s: %w", rollout, err)
	}
	return nil
}

// LabelNamespace merge-patches labels onto the release namespace, creating it first when Helm has not yet.
func (c *Cluster) LabelNamespace(ctx context.Context, labels map[string]string) error {
	patch, err := json.Marshal(map[string]any{"metadata": map[string]any{"labels": labels}})
	if err != nil {
		return err
	}
	_, err = c.Client.CoreV1().Namespaces().Patch(ctx, c.Namespace, types.MergePatchType, patch, metav1.PatchOptions{})
	if apierrors.IsNotFound(err) {
		_, err = c.Client.CoreV1().Namespaces().Create(ctx, &corev1.Namespace{ObjectMeta: metav1.ObjectMeta{Name: c.Namespace, Labels: labels}}, metav1.CreateOptions{})
	}
	return err
}

// ScaleDeployment sets a Deployment's replicas and waits: for none of its pods to be left when n is 0 (a replication
// slot is free only once the old pod is gone), for all of them to be ready otherwise.
func (c *Cluster) ScaleDeployment(ctx context.Context, name string, n int32, timeout time.Duration) error {
	patch := fmt.Sprintf(`{"spec":{"replicas":%d}}`, n)
	if _, err := c.Client.AppsV1().Deployments(c.Namespace).Patch(ctx, name, types.MergePatchType, []byte(patch), metav1.PatchOptions{}); err != nil {
		return fmt.Errorf("scale %s to %d: %w", name, n, err)
	}
	if n > 0 {
		return c.WaitReady(ctx, timeout, nil, name)
	}
	ctx, cancel := context.WithTimeout(ctx, timeout)
	defer cancel()
	for {
		pods, err := c.Client.CoreV1().Pods(c.Namespace).List(ctx, metav1.ListOptions{LabelSelector: "app.kubernetes.io/name=" + name})
		if err == nil && len(pods.Items) == 0 {
			return nil
		}
		select {
		case <-ctx.Done():
			return fmt.Errorf("scale %s to 0: pods still present after %v", name, timeout)
		case <-time.After(500 * time.Millisecond):
		}
	}
}
