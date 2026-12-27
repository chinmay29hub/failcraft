package render

import (
	"bytes"
	"encoding/json"
	"os"
	"reflect"
	"strconv"
	"strings"
	"testing"

	"helm.sh/helm/v4/pkg/chart/common"
	"helm.sh/helm/v4/pkg/chart/common/util"
	"helm.sh/helm/v4/pkg/engine"
	appsv1 "k8s.io/api/apps/v1"
	corev1 "k8s.io/api/core/v1"
	"k8s.io/apimachinery/pkg/api/resource"

	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
	"github.com/chinmay29hub/failcraft/cli/internal/images"
	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

const (
	ns         = "failcraft-flashsale"
	goldenPath = "testdata/preset1.golden.yaml"
)

var testSecrets = stack.Secrets{PGSuper: strings.Repeat("a", 32), PGApp: strings.Repeat("b", 32),
	Valkey: strings.Repeat("c", 32), RabbitMQ: strings.Repeat("d", 32), GateKey: strings.Repeat("e", 32)}

func preset(t *testing.T, n string) map[string]any {
	t.Helper()
	_, raw, err := flashsale.ResolveDesign(os.DirFS("../../../../testdata/flashsale"), n)
	if err != nil {
		t.Fatal(err)
	}
	var m map[string]any
	if err := json.Unmarshal(raw, &m); err != nil {
		t.Fatal(err)
	}
	return m
}

func box(d map[string]any, id string) map[string]any {
	for _, b := range d["boxes"].([]any) {
		if m := b.(map[string]any); m["id"] == id {
			return m
		}
	}
	return nil
}

// render maps a decoded design through flashsale.Services (Target k8s) and Render.
func render(t *testing.T, d map[string]any) ([]Manifest, error) {
	t.Helper()
	raw, err := json.Marshal(d)
	if err != nil {
		t.Fatal(err)
	}
	design, err := flashsale.ParseDesign(raw)
	if err != nil {
		t.Fatal(err)
	}
	tbl, err := images.Load()
	if err != nil {
		t.Fatal(err)
	}
	svcs, err := flashsale.Services(design, flashsale.RenderOptions{Images: tbl, Secrets: testSecrets, Target: "k8s", Namespace: ns})
	if err != nil {
		return nil, err
	}
	return Render(ns, flashsale.SimID, svcs)
}

func mustRender(t *testing.T, d map[string]any) []Manifest {
	t.Helper()
	ms, err := render(t, d)
	if err != nil {
		t.Fatal(err)
	}
	return ms
}

func find[T any](t *testing.T, ms []Manifest, kind, name string) T {
	t.Helper()
	for _, m := range ms {
		if m.Kind == kind && m.Name == name {
			return m.Obj.(T)
		}
	}
	t.Fatalf("no %s %q", kind, name)
	var zero T
	return zero
}

func TestPreset1Golden(t *testing.T) {
	got, err := YAML(mustRender(t, preset(t, "1")))
	if err != nil {
		t.Fatal(err)
	}
	if os.Getenv("UPDATE_GOLDENS") != "" {
		if err := os.WriteFile(goldenPath, got, 0o600); err != nil {
			t.Fatal(err)
		}
	}
	want, err := os.ReadFile(goldenPath)
	if err != nil {
		t.Fatal(err)
	}
	if !bytes.Equal(got, want) {
		t.Fatalf("manifests differ from %s (UPDATE_GOLDENS=1 rewrites it)", goldenPath)
	}
}

func TestRenderIsDeterministic(t *testing.T) {
	first, err := YAML(mustRender(t, preset(t, "1")))
	if err != nil {
		t.Fatal(err)
	}
	for range 20 {
		got, err := YAML(mustRender(t, preset(t, "1")))
		if err != nil {
			t.Fatal(err)
		}
		if !bytes.Equal(got, first) {
			t.Fatal("two renders differ")
		}
	}
}

func TestCheckoutIsOneDeploymentWithPodName(t *testing.T) {
	d := preset(t, "1")
	box(d, "checkout")["replicas"] = 3
	ms := mustRender(t, d)
	dep := find[*appsv1.Deployment](t, ms, "Deployment", "checkout")
	if dep.Spec.Replicas == nil || *dep.Spec.Replicas != 3 {
		t.Errorf("replicas = %v", dep.Spec.Replicas)
	}
	env := dep.Spec.Template.Spec.Containers[0].Env
	if len(env) != 1 || env[0].Name != "FAILCRAFT_POD_NAME" || env[0].ValueFrom == nil || env[0].ValueFrom.FieldRef == nil ||
		env[0].ValueFrom.FieldRef.FieldPath != "metadata.name" {
		t.Errorf("env = %+v", env)
	}
	if svc := find[*corev1.Service](t, ms, "Service", "checkout-pods"); svc.Spec.ClusterIP != "None" {
		t.Errorf("checkout-pods clusterIP = %q", svc.Spec.ClusterIP)
	}
	var cfg struct {
		Replica *int `json:"replica"`
	}
	sec := find[*corev1.Secret](t, ms, "Secret", "checkout-env")
	if err := json.Unmarshal([]byte(sec.StringData["FAILCRAFT_CONFIG"]), &cfg); err != nil || cfg.Replica == nil || *cfg.Replica != 0 {
		t.Errorf("config replica = %v (%v)", cfg.Replica, err)
	}
	for _, m := range ms {
		if strings.HasPrefix(m.Name, "checkout-1") || m.Name == "checkout-2" || m.Name == "checkout-3" {
			t.Errorf("per-replica object %s %q", m.Kind, m.Name)
		}
	}
}

func TestEntryIsNodePort(t *testing.T) {
	ms := mustRender(t, preset(t, "1"))
	lb := find[*corev1.Service](t, ms, "Service", "lb")
	if lb.Spec.Type != corev1.ServiceTypeNodePort || lb.Spec.Ports[0].Port != 8080 || lb.Spec.Ports[0].NodePort != 30080 {
		t.Errorf("lb = %+v", lb.Spec)
	}
	for _, m := range ms {
		if s, ok := m.Obj.(*corev1.Service); ok && s.Name != "lb" && s.Spec.Type == corev1.ServiceTypeNodePort {
			t.Errorf("Service %q is also a NodePort", s.Name)
		}
	}
}

func containers(ms []Manifest) []corev1.Container {
	var out []corev1.Container
	for _, m := range ms {
		switch o := m.Obj.(type) {
		case *appsv1.Deployment:
			out = append(out, o.Spec.Template.Spec.Containers...)
		case *appsv1.StatefulSet:
			out = append(out, o.Spec.Template.Spec.Containers...)
		}
	}
	return out
}

func TestSecretsAreNotInlined(t *testing.T) {
	ms := mustRender(t, preset(t, "1"))
	cs := containers(ms)
	if len(cs) != 5 {
		t.Fatalf("%d containers, want 5", len(cs))
	}
	for _, c := range cs {
		for _, e := range c.Env {
			if strings.Contains(e.Value, testSecrets.PGApp) || strings.Contains(e.Value, testSecrets.PGSuper) {
				t.Errorf("container %s env %s inlines a password", c.Name, e.Name)
			}
		}
		for _, a := range c.Args {
			if strings.Contains(a, testSecrets.PGApp) || strings.Contains(a, testSecrets.PGSuper) {
				t.Errorf("container args inline a password: %q", a)
			}
		}
	}
	sec := find[*corev1.Secret](t, ms, "Secret", "checkout-env")
	if !strings.Contains(sec.StringData["FAILCRAFT_DSN"], testSecrets.PGApp) {
		t.Errorf("checkout-env FAILCRAFT_DSN = %q", sec.StringData["FAILCRAFT_DSN"])
	}
	dep := find[*appsv1.Deployment](t, ms, "Deployment", "checkout")
	if ef := dep.Spec.Template.Spec.Containers[0].EnvFrom; len(ef) != 1 || ef[0].SecretRef == nil || ef[0].SecretRef.Name != "checkout-env" {
		t.Errorf("envFrom = %+v", ef)
	}
}

func TestHardenedSecurityContext(t *testing.T) {
	ms := mustRender(t, preset(t, "1"))
	pod := find[*appsv1.Deployment](t, ms, "Deployment", "checkout").Spec.Template.Spec
	if p := pod.SecurityContext; p == nil || p.RunAsNonRoot == nil || !*p.RunAsNonRoot {
		t.Errorf("checkout pod securityContext = %+v", p)
	}
	if pod.TerminationGracePeriodSeconds == nil || *pod.TerminationGracePeriodSeconds != 2 {
		t.Errorf("terminationGracePeriodSeconds = %v", pod.TerminationGracePeriodSeconds)
	}
	c := pod.Containers[0]
	sc := c.SecurityContext
	if sc == nil || sc.AllowPrivilegeEscalation == nil || *sc.AllowPrivilegeEscalation ||
		sc.Capabilities == nil || !reflect.DeepEqual(sc.Capabilities.Drop, []corev1.Capability{"ALL"}) || sc.Capabilities.Add != nil ||
		sc.SeccompProfile == nil || sc.SeccompProfile.Type != corev1.SeccompProfileTypeRuntimeDefault {
		t.Errorf("checkout container securityContext = %+v", sc)
	}
	if c.ImagePullPolicy != corev1.PullNever {
		t.Errorf("imagePullPolicy = %q", c.ImagePullPolicy)
	}

	// Ruling P8-13f: postgres keeps its CapAdd and is not runAsNonRoot (the entrypoint starts as root, then drops).
	pg := find[*appsv1.StatefulSet](t, ms, "StatefulSet", "pg").Spec.Template.Spec
	if pg.SecurityContext != nil && pg.SecurityContext.RunAsNonRoot != nil {
		t.Errorf("pg pod securityContext = %+v", pg.SecurityContext)
	}
	want := []corev1.Capability{"CHOWN", "DAC_OVERRIDE", "FOWNER", "SETGID", "SETUID"}
	if sc := pg.Containers[0].SecurityContext; sc == nil || sc.Capabilities == nil || !reflect.DeepEqual(sc.Capabilities.Add, want) {
		t.Errorf("pg container securityContext = %+v", sc)
	}
	if pg.TerminationGracePeriodSeconds != nil {
		t.Errorf("pg (SlowStop) terminationGracePeriodSeconds = %v", *pg.TerminationGracePeriodSeconds)
	}
	if p := pg.Containers[0].ImagePullPolicy; p != corev1.PullIfNotPresent {
		t.Errorf("pg imagePullPolicy = %q", p)
	}
}

func TestPostgresIsStatefulSet(t *testing.T) {
	ms := mustRender(t, preset(t, "1"))
	sts := find[*appsv1.StatefulSet](t, ms, "StatefulSet", "pg")
	if sts.Spec.ServiceName != "pg" {
		t.Errorf("serviceName = %q", sts.Spec.ServiceName)
	}
	vct := sts.Spec.VolumeClaimTemplates
	if len(vct) != 1 || vct[0].Name != "pg-data" || vct[0].Spec.StorageClassName != nil ||
		!vct[0].Spec.Resources.Requests.Storage().Equal(resource.MustParse("1Gi")) {
		t.Fatalf("volumeClaimTemplates = %+v", vct)
	}
	c := sts.Spec.Template.Spec.Containers[0]
	if len(c.VolumeMounts) != 1 || c.VolumeMounts[0].Name != "pg-data" || c.VolumeMounts[0].MountPath != "/var/lib/postgresql" {
		t.Errorf("volumeMounts = %+v", c.VolumeMounts)
	}
	if len(c.Args) == 0 || c.Args[0] != "postgres" || len(c.Command) != 0 {
		t.Errorf("command = %q args = %q", c.Command, c.Args)
	}
	if p := c.ReadinessProbe; p == nil || p.Exec == nil || p.Exec.Command[0] != "pg_isready" || p.PeriodSeconds != 1 || p.InitialDelaySeconds != 1 || p.TimeoutSeconds != 3 || p.FailureThreshold != 3 {
		t.Errorf("readinessProbe = %+v", p)
	}
	if got := c.Resources.Limits.Cpu().String(); got != "4" {
		t.Errorf("cpu limit = %s", got)
	}
	if got := c.Resources.Requests.Memory().String(); got != "144Mi" {
		t.Errorf("memory request = %s", got)
	}
	for _, m := range ms {
		if m.Kind == "Deployment" && m.Name == "pg" {
			t.Error("pg is also a Deployment")
		}
	}
}

func TestToxiproxyServiceCarriesProxyPorts(t *testing.T) {
	svc := find[*corev1.Service](t, mustRender(t, preset(t, "1")), "Service", "fc-toxiproxy")
	var got []int32
	for _, p := range svc.Spec.Ports {
		got = append(got, p.Port)
		if p.Name != "p"+strconv.Itoa(int(p.Port)) || p.TargetPort.IntValue() != int(p.Port) {
			t.Errorf("port %+v", p)
		}
	}
	if !reflect.DeepEqual(got, []int32{8474, 15432, 18080}) {
		t.Errorf("ports = %v", got)
	}
}

func TestNginxResolvesPods(t *testing.T) {
	d := preset(t, "1")
	conf := find[*corev1.ConfigMap](t, mustRender(t, d), "ConfigMap", "lb-files").Data["f0"]
	for _, want := range []string{
		"server checkout-pods.failcraft-flashsale.svc.cluster.local:8080 resolve;",
		"resolver kube-dns.kube-system.svc.cluster.local valid=1s ipv6=off;",
		"zone checkout 64k;",
		"proxy_next_upstream off;",
		"proxy_ignore_client_abort on;",
	} {
		if !strings.Contains(conf, want) {
			t.Errorf("nginx.conf lacks %q:\n%s", want, conf)
		}
	}
	box(d, "lb")["algorithm"] = "p2c"
	conf = find[*corev1.ConfigMap](t, mustRender(t, d), "ConfigMap", "lb-files").Data["f0"]
	if !strings.Contains(conf, "random two least_conn;") {
		t.Errorf("p2c nginx.conf:\n%s", conf)
	}
	dep := find[*appsv1.Deployment](t, mustRender(t, d), "Deployment", "lb")
	m := dep.Spec.Template.Spec.Containers[0].VolumeMounts
	if len(m) != 1 || m[0].MountPath != "/etc/nginx/nginx.conf" || m[0].SubPath != "f0" || !m[0].ReadOnly {
		t.Errorf("lb volumeMounts = %+v", m)
	}
}

func TestInvalidKubeNamesRefused(t *testing.T) {
	d := preset(t, "1")
	box(d, "pg")["id"] = "pg-"
	for _, l := range d["links"].([]any) {
		if m := l.(map[string]any); m["to"] == "pg" {
			m["to"] = "pg-"
		}
	}
	_, err := render(t, d)
	if err == nil || !strings.Contains(err.Error(), `box pg-: "pg-" is not a valid Kubernetes name`) {
		t.Fatalf("err = %v", err)
	}
}

func TestChartEscapesTemplates(t *testing.T) {
	ms, err := Render(ns, "flashsale", []stack.Service{{Name: "web", Box: "web", Kind: "x", Image: "img",
		Files: []stack.File{{Target: "/etc/x.conf", Content: "{{ x }}"}}}})
	if err != nil {
		t.Fatal(err)
	}
	ch, err := Chart("failcraft-flashsale", "0.1.0", ms)
	if err != nil {
		t.Fatal(err)
	}
	var tpl string
	for _, f := range ch.Templates {
		if f.Name == "templates/configmap-web-files.yaml" {
			tpl = string(f.Data)
		}
	}
	if !strings.Contains(tpl, `{{ "{{" }} x }}`) {
		t.Fatalf("template not escaped:\n%s", tpl)
	}
	vals, err := util.ToRenderValues(ch, map[string]any{}, common.ReleaseOptions{Name: "failcraft-flashsale", Namespace: ns}, nil)
	if err != nil {
		t.Fatal(err)
	}
	out, err := engine.Render(ch, vals)
	if err != nil {
		t.Fatal(err)
	}
	got := out["failcraft-flashsale/templates/configmap-web-files.yaml"]
	if !strings.Contains(got, "f0: '{{ x }}'") {
		t.Errorf("rendered template:\n%s", got)
	}
	if len(ch.Templates) != len(ms) {
		t.Errorf("%d templates for %d manifests", len(ch.Templates), len(ms))
	}
}

func TestPresets1To4Render(t *testing.T) {
	for _, n := range []string{"1", "2", "3", "4"} {
		ms := mustRender(t, preset(t, n))
		if _, err := YAML(ms); err != nil {
			t.Errorf("preset %s: %v", n, err)
		}
		if _, err := Chart("failcraft-flashsale", "0.1.0", ms); err != nil {
			t.Errorf("preset %s: %v", n, err)
		}
	}
}
