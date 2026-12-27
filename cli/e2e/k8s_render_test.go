package e2e

import (
	"os"
	"path/filepath"
	"strings"
	"testing"

	appsv1 "k8s.io/api/apps/v1"
	corev1 "k8s.io/api/core/v1"
	"sigs.k8s.io/yaml"

	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
	"github.com/chinmay29hub/failcraft/cli/internal/images"
	"github.com/chinmay29hub/failcraft/cli/internal/kube/render"
	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

// TestKubeRenderedPresetsAreWellFormed renders every Kubernetes-capable preset to manifests and validates them. It
// needs no cluster and no kubectl: it only reads files and runs the renderer, so it runs under plain `go test`.
func TestKubeRenderedPresetsAreWellFormed(t *testing.T) {
	files, err := filepath.Glob("../../testdata/flashsale/presets/*.json")
	if err != nil || len(files) == 0 {
		t.Fatalf("presets: %v %v", files, err)
	}
	imgs, err := images.Load()
	if err != nil {
		t.Fatal(err)
	}
	secrets, err := stack.NewSecrets()
	if err != nil {
		t.Fatal(err)
	}
	rendered := 0
	for _, f := range files {
		name := strings.TrimSuffix(filepath.Base(f), ".json")
		t.Run(name, func(t *testing.T) {
			raw, err := os.ReadFile(f) //nolint:gosec // repo test data
			if err != nil {
				t.Fatal(err)
			}
			d, err := flashsale.ParseDesign(raw)
			if err != nil {
				t.Fatal(err)
			}
			if msgs := d.UnsupportedFor("k8s"); len(msgs) > 0 {
				t.Skipf("not for Kubernetes: %s", strings.Join(msgs, "; "))
			}
			ns := "failcraft-" + name
			svcs, err := flashsale.Services(d, flashsale.RenderOptions{Images: imgs, Secrets: secrets, Target: "k8s", Namespace: ns})
			if err != nil {
				t.Skipf("no Kubernetes services: %v", err) // a design the renderer refuses is covered by its own tests
			}
			ms, err := render.Render(ns, "flashsale", svcs)
			if err != nil {
				t.Fatal(err)
			}
			rendered++
			krValidate(t, ns, ms)
		})
	}
	if rendered < 4 {
		t.Fatalf("only %d presets rendered for Kubernetes; expected at least presets 1-4", rendered)
	}
}

func krValidate(t *testing.T, ns string, ms []render.Manifest) {
	t.Helper()
	y, err := render.YAML(ms)
	if err != nil {
		t.Fatal(err)
	}
	// Every document must parse and carry the identity fields kubectl insists on.
	for i, doc := range strings.Split(string(y), "\n---\n") {
		var m struct {
			APIVersion string `json:"apiVersion"`
			Kind       string `json:"kind"`
			Metadata   struct {
				Name, Namespace string
			} `json:"metadata"`
		}
		if err := yaml.Unmarshal([]byte(doc), &m); err != nil || m.APIVersion == "" || m.Kind == "" || m.Metadata.Name == "" {
			t.Fatalf("document %d is not a named object: %v\n%s", i, err, doc)
		}
		if m.Metadata.Namespace != "" && m.Metadata.Namespace != ns {
			t.Errorf("%s/%s is in namespace %q, want %q", m.Kind, m.Metadata.Name, m.Metadata.Namespace, ns)
		}
	}
	workloads := 0
	for _, m := range ms {
		var pod *corev1.PodSpec
		switch o := m.Obj.(type) {
		case *appsv1.Deployment:
			pod, workloads = &o.Spec.Template.Spec, workloads+1
			krNamespace(t, m, o.Namespace, ns)
		case *appsv1.StatefulSet:
			pod, workloads = &o.Spec.Template.Spec, workloads+1
			krNamespace(t, m, o.Namespace, ns)
		}
		if pod == nil {
			continue
		}
		for _, c := range pod.Containers {
			who := m.Kind + "/" + m.Name + "/" + c.Name
			if i := strings.LastIndex(c.Image, ":"); i < 0 || strings.HasSuffix(strings.SplitN(c.Image, "@", 2)[0], ":latest") {
				t.Errorf("%s: image %q is untagged or latest", who, c.Image)
			}
			// A design may leave a CPU request or limit unset on purpose (that is what some presets study); memory is always requested.
			if c.Resources.Requests.Memory().IsZero() {
				t.Errorf("%s: no memory request: %+v", who, c.Resources)
			}
			// Toxiproxy's image has no shell to probe with, so it is the one container without a readiness probe.
			if c.ReadinessProbe == nil && m.Name != "fc-toxiproxy" {
				t.Errorf("%s: no readiness probe", who)
			}
		}
	}
	if workloads == 0 {
		t.Error("no Deployment or StatefulSet rendered")
	}
}

func krNamespace(t *testing.T, m render.Manifest, got, want string) {
	t.Helper()
	if got != want {
		t.Errorf("%s/%s namespace %q, want %q", m.Kind, m.Name, got, want)
	}
}
