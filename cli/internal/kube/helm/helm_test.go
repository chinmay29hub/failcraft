package helm

import (
	"context"
	"strings"
	"testing"
	"time"

	"k8s.io/apimachinery/pkg/api/meta"
	"k8s.io/apimachinery/pkg/runtime/schema"
	"k8s.io/cli-runtime/pkg/genericclioptions"
	"k8s.io/client-go/rest"

	chart "helm.sh/helm/v4/pkg/chart/v2"
	hkube "helm.sh/helm/v4/pkg/kube"
	rcommon "helm.sh/helm/v4/pkg/release/common"
	release "helm.sh/helm/v4/pkg/release/v1"

	"helm.sh/helm/v4/pkg/chart/common"

	"github.com/chinmay29hub/failcraft/cli/internal/kube"
)

func testChart() *chart.Chart {
	return &chart.Chart{
		Metadata: &chart.Metadata{APIVersion: "v2", Name: "x", Version: "0.1.0"},
		Templates: []*common.File{{Name: "templates/cm.yaml", Data: []byte(
			"apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: x\ndata:\n  k: {{ .Values.k | quote }}\n")}},
		Values: map[string]any{"k": "v"},
	}
}

func TestApplyInstallsThenUpgrades(t *testing.T) {
	r := NewMemory()
	rel := Release{Name: "x", Namespace: "xs", Chart: testChart(), Values: map[string]any{"k": "w"}, Wait: true, Timeout: time.Minute, CreateNamespace: true}
	for range 2 {
		if err := r.Apply(context.Background(), rel); err != nil {
			t.Fatal(err)
		}
	}
	cfg, err := r.config("xs")
	if err != nil {
		t.Fatal(err)
	}
	last, err := cfg.Releases.Last("x")
	if err != nil {
		t.Fatal(err)
	}
	got := last.(*release.Release)
	if got.Version != 2 || got.Info.Status != rcommon.StatusDeployed || got.Namespace != "xs" {
		t.Fatalf("last release = revision %d, status %s, namespace %q; want 2, deployed, xs", got.Version, got.Info.Status, got.Namespace)
	}
	v, ok, err := r.Installed("x", "xs")
	if err != nil || !ok || v != "0.1.0" {
		t.Fatalf("Installed = (%q, %v, %v), want (0.1.0, true, nil)", v, ok, err)
	}
	if _, ok, err := r.Installed("x", "other"); ok || err != nil {
		t.Fatalf("Installed in another namespace = (%v, %v), want (false, nil)", ok, err)
	}
}

func TestUninstallMissingIsNil(t *testing.T) {
	r := NewMemory()
	if err := r.Uninstall(context.Background(), "nope", "xs"); err != nil {
		t.Fatalf("Uninstall of a missing release = %v, want nil", err)
	}
	rel := Release{Name: "x", Namespace: "xs", Chart: testChart(), Timeout: time.Minute}
	if err := r.Apply(context.Background(), rel); err != nil {
		t.Fatal(err)
	}
	if err := r.Uninstall(context.Background(), "x", "xs"); err != nil {
		t.Fatal(err)
	}
	if _, ok, err := r.Installed("x", "xs"); ok || err != nil {
		t.Fatalf("Installed after Uninstall = (%v, %v), want (false, nil)", ok, err)
	}
}

// mappedGetter is kube.Cluster's own getter (kubeconfig namespace = the project) with a static REST mapper, so
// Build maps kinds without a cluster.
type mappedGetter struct {
	genericclioptions.RESTClientGetter
}

func (mappedGetter) ToRESTMapper() (meta.RESTMapper, error) {
	m := meta.NewDefaultRESTMapper(nil)
	m.Add(schema.GroupVersionKind{Version: "v1", Kind: "ConfigMap"}, meta.RESTScopeNamespace)
	return m, nil
}

// An add-on resource without metadata.namespace lands in its release's namespace, not the project's.
func TestClusterConfigDefaultsToReleaseNamespace(t *testing.T) {
	c := &kube.Cluster{Name: "failcraft-flashsale", Namespace: "failcraft-flashsale", REST: &rest.Config{Host: "https://127.0.0.1:1"}}
	cfg, err := clusterConfig(mappedGetter{c.RESTClientGetter()}, "envoy-gateway-system")
	if err != nil {
		t.Fatal(err)
	}
	res, err := cfg.KubeClient.Build(strings.NewReader("apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: x\n"), false)
	if err != nil {
		t.Fatal(err)
	}
	if len(res) != 1 || res[0].Namespace != "envoy-gateway-system" {
		t.Fatalf("built %v; want one ConfigMap in envoy-gateway-system", res)
	}
}

// A release left pending by an interrupted run (Helm refuses to upgrade it) is replaced by a fresh install.
func TestApplyReplacesPendingRelease(t *testing.T) {
	for _, st := range []rcommon.Status{rcommon.StatusPendingInstall, rcommon.StatusPendingUpgrade, rcommon.StatusPendingRollback} {
		t.Run(string(st), func(t *testing.T) {
			r := NewMemory()
			cfg, err := r.config("xs")
			if err != nil {
				t.Fatal(err)
			}
			seed := &release.Release{Name: "x", Namespace: "xs", Version: 1, Chart: testChart(), Info: &release.Info{Status: st}}
			if err := cfg.Releases.Create(seed); err != nil {
				t.Fatal(err)
			}
			if err := r.Apply(context.Background(), Release{Name: "x", Namespace: "xs", Chart: testChart(), Timeout: time.Minute}); err != nil {
				t.Fatalf("Apply over a %s release: %v", st, err)
			}
			last, err := cfg.Releases.Last("x")
			if err != nil {
				t.Fatal(err)
			}
			if got := last.(*release.Release); got.Info.Status != rcommon.StatusDeployed {
				t.Fatalf("last release status %s, want deployed", got.Info.Status)
			}
		})
	}
}

func TestFieldManagerDoesNotDependOnTheBinaryName(t *testing.T) {
	if hkube.ManagedFieldsManager != "failcraft" {
		t.Fatalf("field manager = %q", hkube.ManagedFieldsManager)
	}
}
