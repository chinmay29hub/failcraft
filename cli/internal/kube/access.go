package kube

import (
	"context"
	"fmt"
	"io"
	"net/http"
	"slices"
	"strings"
	"sync"
	"time"

	corev1 "k8s.io/api/core/v1"
	apierrors "k8s.io/apimachinery/pkg/api/errors"
	metav1 "k8s.io/apimachinery/pkg/apis/meta/v1"
	"k8s.io/client-go/tools/portforward"
	"k8s.io/client-go/transport/spdy"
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
		case apierrors.IsNotFound(err):
			out = append(out, name+" (not found)")
		default:
			return nil, err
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
