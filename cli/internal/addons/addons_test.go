package addons

import (
	"bytes"
	"context"
	"os"
	"path/filepath"
	"regexp"
	"slices"
	"strings"
	"testing"

	"github.com/chinmay29hub/failcraft/cli/internal/kube/helm"
)

func load(t *testing.T) Catalogue {
	t.Helper()
	c, err := Load()
	if err != nil {
		t.Fatal(err)
	}
	return c
}

func TestCatalogueIsPinned(t *testing.T) {
	c := load(t)
	want := []string{"argo-rollouts", "chaos-mesh", "cloudnative-pg", "envoy-gateway", "istio-base", "istio-cni", "istiod", "keda", "metrics-server", "strimzi", "traefik", "ztunnel"}
	if got := slices.Sorted(func(yield func(string) bool) {
		for k := range c {
			if !yield(k) {
				return
			}
		}
	}); !slices.Equal(got, want) {
		t.Fatalf("catalogue = %v, want %v", got, want)
	}
	sha := regexp.MustCompile(`^[0-9a-f]{64}$`)
	src := regexp.MustCompile(`^(https://.+\.tgz|oci://.+@sha256:[0-9a-f]{64})$`)
	for _, n := range DefaultAddons {
		if _, ok := c[n]; !ok {
			t.Errorf("default add-on %s is not in the catalogue", n)
		}
	}
	for n, a := range c {
		if a.Name != n || a.Release != n {
			t.Errorf("%s: name %q, release %q, want both %q", n, a.Name, a.Release, n)
		}
		if !sha.MatchString(a.SHA256) {
			t.Errorf("%s: sha256 %q is not pinned", n, a.SHA256)
		}
		if !src.MatchString(a.Source) {
			t.Errorf("%s: source %q is not an https .tgz or an oci digest", n, a.Source)
		}
		if a.Version == "" || a.Chart == "" || a.Repo == "" {
			t.Errorf("%s: repo %q, chart %q, version %q must be set", n, a.Repo, a.Chart, a.Version)
		}
		if a.Namespace == "" || a.Namespace == "default" {
			t.Errorf("%s: namespace %q", n, a.Namespace)
		}
	}
}

func TestCatalogueLicencesAreOSI(t *testing.T) {
	for n, a := range load(t) {
		if !slices.Contains([]string{"Apache-2.0", "MIT", "BSD-3-Clause"}, a.License) {
			t.Errorf("%s: licence %q", n, a.License)
		}
	}
}

func TestCatalogueHasNoForbiddenImages(t *testing.T) {
	for n, a := range load(t) {
		for _, im := range a.Images {
			if strings.Contains(im, "bitnami/") {
				t.Errorf("%s: image %s", n, im)
			}
		}
		if n != "istio-base" && len(a.Images) == 0 {
			t.Errorf("%s: no images recorded", n)
		}
	}
}

func names(as []Addon) []string {
	out := make([]string, len(as))
	for i, a := range as {
		out[i] = a.Name
	}
	return out
}

func TestOrderAddsRequirements(t *testing.T) {
	c := load(t)
	for _, tc := range []struct{ in, want []string }{
		{[]string{"ztunnel"}, []string{"istio-base", "istiod", "istio-cni", "ztunnel"}},
		{[]string{"metrics-server", "keda"}, []string{"keda", "metrics-server"}},
		{[]string{"ztunnel", "istiod", "keda"}, []string{"istio-base", "istiod", "istio-cni", "keda", "ztunnel"}},
	} {
		got, err := c.Order(tc.in)
		if err != nil {
			t.Fatal(err)
		}
		if !slices.Equal(names(got), tc.want) {
			t.Errorf("Order(%v) = %v, want %v", tc.in, names(got), tc.want)
		}
	}
	if _, err := c.Order([]string{"nope"}); err == nil || !strings.Contains(err.Error(), "nope") {
		t.Fatalf("Order(nope) = %v, want an error naming nope", err)
	}
	cyc := Catalogue{"a": {Name: "a", Requires: []string{"b"}}, "b": {Name: "b", Requires: []string{"a"}}}
	if _, err := cyc.Order([]string{"a"}); err == nil || !strings.Contains(err.Error(), "cycle") {
		t.Fatalf("Order over a cycle = %v, want a cycle error", err)
	}
}

func TestInstallSkipsCurrentVersion(t *testing.T) {
	tgz := chartTgz(t)
	dir := t.TempDir()
	cache := filepath.Join(dir, Sum(tgz)+".tgz")
	if err := os.WriteFile(cache, tgz, 0o600); err != nil {
		t.Fatal(err)
	}
	// The source is unreachable: only the seeded cache can supply the chart.
	c := Catalogue{"x": {Name: "x", Chart: "x", Version: "0.1.0", Source: "https://127.0.0.1:1/x-0.1.0.tgz", SHA256: Sum(tgz), Release: "x", Namespace: "xs"}}
	r := helm.NewMemory()
	var out bytes.Buffer
	if err := c.Install(context.Background(), r, []string{"x"}, dir, &out); err != nil {
		t.Fatal(err)
	}
	if v, ok, err := r.Installed("x", "xs"); err != nil || !ok || v != "0.1.0" {
		t.Fatalf("Installed = (%q, %v, %v)", v, ok, err)
	}
	// With the cache gone, a second Fetch (and so an Apply, revision 2) would fail on the dead source.
	if err := os.Remove(cache); err != nil {
		t.Fatal(err)
	}
	if err := c.Install(context.Background(), r, []string{"x"}, dir, &out); err != nil {
		t.Fatalf("second Install did not skip the current version: %v", err)
	}
	if got := out.String(); strings.Count(got, "\n") != 2 || !strings.Contains(got, "already installed") {
		t.Fatalf("progress = %q, want one line per add-on per Install", got)
	}

	// A different pinned version is applied again.
	c["x"] = Addon{Name: "x", Chart: "x", Version: "0.2.0", Source: "https://127.0.0.1:1/x-0.2.0.tgz", SHA256: Sum(tgz), Release: "x", Namespace: "xs"}
	if err := c.Install(context.Background(), r, []string{"x"}, dir, &out); err == nil {
		t.Fatal("Install of a new version did not fetch")
	}
}

// Chart 43.4.0 defaults ports.traefik (admin) to 8080; the web entrypoint on 8080 duplicates the containerPort
// and server-side apply rejects the Deployment.
func TestTraefikAdminPortDoesNotCollideWithWeb(t *testing.T) {
	ports := load(t)["traefik"].Values["ports"].(map[string]any)
	port := func(n string) any { return ports[n].(map[string]any)["port"] }
	if port("traefik") == nil || port("traefik") == port("web") {
		t.Fatalf("admin port %v collides with web port %v", port("traefik"), port("web"))
	}
}
