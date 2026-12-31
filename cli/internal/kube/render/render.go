// Package render maps target-neutral stack services onto Kubernetes objects, as YAML or as a Helm chart.
package render

import (
	"bytes"
	"fmt"
	"maps"
	"math"
	"slices"
	"strings"

	appsv1 "k8s.io/api/apps/v1"
	corev1 "k8s.io/api/core/v1"
	"k8s.io/apimachinery/pkg/api/resource"
	metav1 "k8s.io/apimachinery/pkg/apis/meta/v1"
	"k8s.io/apimachinery/pkg/util/intstr"
	"sigs.k8s.io/yaml"

	"github.com/chinmay29hub/failcraft/cli/internal/kube/kind"
	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

// Manifest is one Kubernetes object. Obj is a k8s.io/api typed object, or map[string]any for CRDs.
type Manifest struct {
	APIVersion, Kind, Name string
	Obj                    any
}

// nonRootUID is the numeric user of every runAsNonRoot pod: distroless "nonroot". The kubelet admits
// runAsNonRoot only for a numeric non-zero user, and failcraft-services declares USER "nonroot:nonroot" (a name)
// while Toxiproxy declares none (root); nginx-unprivileged runs under any uid with group 0.
const nonRootUID = 65532

// kindRank orders YAML output; kinds not listed (CRDs) follow, by kind name.
var kindRank = map[string]int{
	"Secret": 0, "ConfigMap": 1, "ResourceQuota": 2, "Service": 3, "StatefulSet": 4, "Deployment": 5, "Rollout": 5,
	"EnvoyProxy": 6, "GatewayClass": 7, "Gateway": 8, "HTTPRoute": 9,
}

// Render maps each service onto its Secret, ConfigMap, Services and Deployment or StatefulSet in namespace ns.
func Render(ns, sim string, svcs []stack.Service) ([]Manifest, error) {
	return renderServices(ns, sim, svcs, false)
}

// RenderWithCapacity places the workloads under a namespace request quota.
func RenderWithCapacity(ns, sim string, svcs []stack.Service, nodes int, perNode stack.Resources) ([]Manifest, error) {
	quota, err := CapacityQuota(ns, nodes, perNode)
	if err != nil {
		return nil, err
	}
	out, err := renderServices(ns, sim, svcs, true)
	if err != nil {
		return nil, err
	}
	return append(out, quota), nil
}

// CapRequestMilli is the CPU request of a service whose box caps its cores. The cap is a limit, as Docker's --cpus;
// without a request Kubernetes would reserve the whole limit, and an 8-core Postgres would never schedule on an
// 8-CPU machine. One CPU gives the container the weight Docker gives every container (1024 shares).
func CapRequestMilli(limitMilli int64) int64 { return min(limitMilli, 1000) }

func renderServices(ns, sim string, svcs []stack.Service, capacity bool) ([]Manifest, error) {
	var out []Manifest
	seen := map[string]bool{}
	for _, s := range svcs {
		ms, err := service(ns, sim, s, capacity)
		if err != nil {
			return nil, fmt.Errorf("service %q: %w", s.Name, err)
		}
		for _, m := range ms {
			k := m.Kind + "/" + m.Name
			if seen[k] {
				return nil, fmt.Errorf("duplicate %s %q", m.Kind, m.Name)
			}
			seen[k] = true
		}
		out = append(out, ms...)
	}
	return out, nil
}

func service(ns, sim string, s stack.Service, capacity bool) ([]Manifest, error) {
	labels := func() map[string]string {
		return map[string]string{
			"app.kubernetes.io/name": s.Name, "app.kubernetes.io/part-of": "failcraft",
			"dev.failcraft.sim": sim, "dev.failcraft.box": s.Box, "dev.failcraft.kind": s.Kind,
		}
	}
	meta := func(name string) metav1.ObjectMeta {
		return metav1.ObjectMeta{Name: name, Namespace: ns, Labels: labels()}
	}
	if s.CNPG != nil {
		return cnpg(ns, labels(), s), nil
	}
	var out []Manifest
	add := func(apiVersion, kind string, m metav1.ObjectMeta, obj any) {
		out = append(out, Manifest{APIVersion: apiVersion, Kind: kind, Name: m.Name, Obj: obj})
	}

	c := corev1.Container{Name: "main", Image: s.Image, Args: s.Command, ImagePullPolicy: corev1.PullIfNotPresent}
	if s.DevImage {
		c.ImagePullPolicy = corev1.PullNever
	}
	var ports []int32
	for _, p := range s.Ports {
		if p < 1 || p > math.MaxUint16 {
			return nil, fmt.Errorf("port %d out of range", p)
		}
		ports = append(ports, int32(p))
		c.Ports = append(c.Ports, corev1.ContainerPort{ContainerPort: int32(p)})
	}
	if len(s.Env) > 0 {
		sec := &corev1.Secret{TypeMeta: metav1.TypeMeta{APIVersion: "v1", Kind: "Secret"}, ObjectMeta: meta(s.Name + "-env"), StringData: maps.Clone(s.Env)}
		add("v1", "Secret", sec.ObjectMeta, sec)
		c.EnvFrom = []corev1.EnvFromSource{{SecretRef: &corev1.SecretEnvSource{LocalObjectReference: corev1.LocalObjectReference{Name: sec.Name}}}}
	}
	if s.PodName {
		c.Env = []corev1.EnvVar{{Name: "FAILCRAFT_POD_NAME", ValueFrom: &corev1.EnvVarSource{FieldRef: &corev1.ObjectFieldSelector{FieldPath: "metadata.name"}}}}
	}
	if rolloutKind(s) != "" {
		c.Env = append(c.Env, corev1.EnvVar{Name: badReleaseEnv, ValueFrom: &corev1.EnvVarSource{FieldRef: &corev1.ObjectFieldSelector{
			FieldPath: "metadata.annotations['" + stack.BadReleaseAnnotation + "']"}}})
	}
	var pod corev1.PodSpec
	if len(s.Files) > 0 {
		cm := &corev1.ConfigMap{TypeMeta: metav1.TypeMeta{APIVersion: "v1", Kind: "ConfigMap"}, ObjectMeta: meta(s.Name + "-files"), Data: map[string]string{}}
		for i, f := range s.Files {
			key := fmt.Sprintf("f%d", i)
			cm.Data[key] = f.Content
			c.VolumeMounts = append(c.VolumeMounts, corev1.VolumeMount{Name: "files", MountPath: f.Target, SubPath: key, ReadOnly: true})
		}
		add("v1", "ConfigMap", cm.ObjectMeta, cm)
		pod.Volumes = []corev1.Volume{{Name: "files", VolumeSource: corev1.VolumeSource{ConfigMap: &corev1.ConfigMapVolumeSource{LocalObjectReference: corev1.LocalObjectReference{Name: cm.Name}}}}}
	}
	var claims []corev1.PersistentVolumeClaim
	if len(s.Volumes) > 0 && !s.Stateful {
		return nil, fmt.Errorf("volumes need Stateful on Kubernetes")
	}
	for _, v := range s.Volumes {
		claims = append(claims, corev1.PersistentVolumeClaim{
			ObjectMeta: metav1.ObjectMeta{Name: v.Name},
			Spec: corev1.PersistentVolumeClaimSpec{
				AccessModes: []corev1.PersistentVolumeAccessMode{corev1.ReadWriteOnce},
				Resources:   corev1.VolumeResourceRequirements{Requests: corev1.ResourceList{corev1.ResourceStorage: resource.MustParse("1Gi")}},
			},
		})
		c.VolumeMounts = append(c.VolumeMounts, corev1.VolumeMount{Name: v.Name, MountPath: v.Target})
	}
	if h := s.Health; h != nil {
		var cmd []string
		switch {
		case len(h.Test) > 1 && h.Test[0] == "CMD":
			cmd = slices.Clone(h.Test[1:])
		case len(h.Test) == 2 && h.Test[0] == "CMD-SHELL":
			cmd = []string{"sh", "-c", h.Test[1]}
		default:
			return nil, fmt.Errorf("health test %q is neither CMD nor CMD-SHELL", h.Test)
		}
		c.ReadinessProbe = &corev1.Probe{
			ProbeHandler: corev1.ProbeHandler{Exec: &corev1.ExecAction{Command: cmd}},
			// Like Docker's first check: RabbitMQ's probe runs as root and, at t=0, creates a root-owned .erlang.cookie
			// the server (user rabbitmq) then cannot read.
			InitialDelaySeconds: int32(min(h.IntervalS, math.MaxInt32)),                                                                             //nolint:gosec // clamped
			PeriodSeconds:       int32(min(h.IntervalS, math.MaxInt32)), TimeoutSeconds: int32(min(h.TimeoutS, math.MaxInt32)), FailureThreshold: 3, //nolint:gosec // clamped
		}
	}
	if s.CPUs > 0 {
		limit := int64(math.Round(s.CPUs * 1000))
		c.Resources.Limits = corev1.ResourceList{corev1.ResourceCPU: *resource.NewMilliQuantity(limit, resource.DecimalSI)}
		c.Resources.Requests = corev1.ResourceList{corev1.ResourceCPU: *resource.NewMilliQuantity(CapRequestMilli(limit), resource.DecimalSI)}
	}
	if s.MemEstimateMiB > 0 {
		if c.Resources.Requests == nil {
			c.Resources.Requests = corev1.ResourceList{}
		}
		c.Resources.Requests[corev1.ResourceMemory] = *resource.NewQuantity(int64(s.MemEstimateMiB)<<20, resource.BinarySI)
	}
	if s.Hardened {
		caps := &corev1.Capabilities{Drop: []corev1.Capability{"ALL"}}
		for _, a := range s.CapAdd {
			caps.Add = append(caps.Add, corev1.Capability(a))
		}
		c.SecurityContext = &corev1.SecurityContext{
			AllowPrivilegeEscalation: new(false), Capabilities: caps,
			SeccompProfile: &corev1.SeccompProfile{Type: corev1.SeccompProfileTypeRuntimeDefault},
		}
		// A service that adds capabilities back starts as root and drops itself (postgres, ruling P8-13f).
		if len(s.CapAdd) == 0 {
			pod.SecurityContext = &corev1.PodSecurityContext{RunAsNonRoot: new(true), RunAsUser: new(int64(nonRootUID))}
		}
		if !s.SlowStop {
			pod.TerminationGracePeriodSeconds = new(int64(2))
		}
	}
	if s.Kube != nil {
		applyWorkload(&c, &pod, s.Kube)
	}
	if capacity {
		ensureQuotaRequests(&c)
	}
	pod.Containers = []corev1.Container{c}

	if len(ports) > 0 {
		svc := func(name string) *corev1.Service {
			o := &corev1.Service{TypeMeta: metav1.TypeMeta{APIVersion: "v1", Kind: "Service"}, ObjectMeta: meta(name),
				Spec: corev1.ServiceSpec{Type: corev1.ServiceTypeClusterIP, Selector: map[string]string{"app.kubernetes.io/name": s.Name}}}
			for _, p := range ports {
				o.Spec.Ports = append(o.Spec.Ports, corev1.ServicePort{Name: fmt.Sprintf("p%d", p), Port: p, TargetPort: intstr.FromInt32(p)})
			}
			return o
		}
		main := svc(s.Name)
		if s.Entry {
			main.Spec.Type = corev1.ServiceTypeNodePort
			main.Spec.Ports[0].NodePort = kind.EntryNodePort
		}
		add("v1", "Service", main.ObjectMeta, main)
		if s.Kube != nil && s.Kube.Rollout.Kind == "blue_green" {
			p := svc(s.Name + previewSuffix)
			add("v1", "Service", p.ObjectMeta, p)
		}
		if s.Headless {
			h := svc(s.Name + "-pods")
			h.Spec.ClusterIP = corev1.ClusterIPNone
			add("v1", "Service", h.ObjectMeta, h)
		}
	} else if s.Entry || s.Headless {
		return nil, fmt.Errorf("an entry or headless service needs a port")
	}

	replicas := int32(max(1, min(s.Replicas, math.MaxInt32))) //nolint:gosec // clamped
	sel := &metav1.LabelSelector{MatchLabels: map[string]string{"app.kubernetes.io/name": s.Name}}
	tmpl := corev1.PodTemplateSpec{ObjectMeta: metav1.ObjectMeta{Labels: labels()}, Spec: pod}
	if s.Stateful {
		o := &appsv1.StatefulSet{TypeMeta: metav1.TypeMeta{APIVersion: "apps/v1", Kind: "StatefulSet"}, ObjectMeta: meta(s.Name),
			Spec: appsv1.StatefulSetSpec{ServiceName: s.Name, Replicas: &replicas, Selector: sel, Template: tmpl, VolumeClaimTemplates: claims}}
		add("apps/v1", "StatefulSet", o.ObjectMeta, o)
	} else if rolloutKind(s) != "" {
		m, err := rollout(meta(s.Name), s, replicas, sel, tmpl)
		if err != nil {
			return nil, err
		}
		out = append(out, m)
	} else {
		o := &appsv1.Deployment{TypeMeta: metav1.TypeMeta{APIVersion: "apps/v1", Kind: "Deployment"}, ObjectMeta: meta(s.Name),
			Spec: appsv1.DeploymentSpec{Replicas: &replicas, Selector: sel, Template: tmpl}}
		if s.Kube != nil && s.Kube.Rollout.Kind == "rolling_update" {
			o.Spec.Strategy = rollingStrategy(s.Kube.Rollout)
		}
		if s.Kube.CPUAutoscaling() {
			hpa, err := cpuAutoscaler(meta(s.Name), s.Kube.Autoscale)
			if err != nil {
				return nil, err
			}
			o.Spec.Replicas = nil // the HPA owns the count across Helm upgrades
			add(hpa.APIVersion, hpa.Kind, hpa.ObjectMeta, hpa)
		}
		if s.Kube != nil && s.Kube.Autoscale != nil && s.Kube.Autoscale.Kind == "keda" {
			so, err := scaledObject(ns, s.Name, s.Kube.Autoscale)
			if err != nil {
				return nil, err
			}
			o.Spec.Replicas = nil // KEDA's HPA owns the count
			out = append(out, so)
		}
		add("apps/v1", "Deployment", o.ObjectMeta, o)
	}
	return out, nil
}

// sorted orders manifests by kind (kindRank, then CRDs by kind name), then name.
func sorted(ms []Manifest) []Manifest {
	rank := func(k string) int {
		if r, ok := kindRank[k]; ok {
			return r
		}
		return len(kindRank)
	}
	out := slices.Clone(ms)
	slices.SortStableFunc(out, func(a, b Manifest) int {
		if r := rank(a.Kind) - rank(b.Kind); r != 0 {
			return r
		}
		if c := strings.Compare(a.Kind, b.Kind); c != 0 {
			return c
		}
		return strings.Compare(a.Name, b.Name)
	})
	return out
}

// YAML renders the manifests as one multi-document stream, sorted (see sorted). Output is deterministic.
func YAML(ms []Manifest) ([]byte, error) {
	var b bytes.Buffer
	for i, m := range sorted(ms) {
		y, err := yaml.Marshal(m.Obj)
		if err != nil {
			return nil, fmt.Errorf("%s %q: %w", m.Kind, m.Name, err)
		}
		if i > 0 {
			b.WriteString("---\n")
		}
		b.Write(y)
	}
	return b.Bytes(), nil
}
