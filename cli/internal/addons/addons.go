// Package addons is the pinned catalogue of cluster add-ons (charts) failcraft installs into its kind cluster.
// Every chart is pinned by the sha256 of its .tgz; `go run ./cmd/pin-charts` refreshes addons.json.
package addons

import (
	"cmp"
	"context"
	_ "embed"
	"encoding/json"
	"fmt"
	"io"
	"slices"
	"time"

	"github.com/chinmay29hub/failcraft/cli/internal/kube/helm"
)

// Addon is one pinned chart release.
type Addon struct {
	Name      string         `json:"-"`
	Repo      string         `json:"repo"` // https Helm repo URL or oci://registry/path
	Chart     string         `json:"chart"`
	Version   string         `json:"version"`
	Source    string         `json:"source"` // pin-charts: https://…/<chart>-<version>.tgz | oci://<repo>/<chart>@sha256:<manifest>
	SHA256    string         `json:"sha256"` // pin-charts: sha256 of the chart .tgz
	Release   string         `json:"release"`
	Namespace string         `json:"namespace"`
	Values    map[string]any `json:"values"`
	Requires  []string       `json:"requires"`
	MemMiB    int            `json:"mem_mib"` // estimate (research); replaced by owner measurement later
	License   string         `json:"license"`
	Images    []string       `json:"images"` // pin-charts: images the chart renders with Values
}

// Catalogue maps add-on names to their pins.
type Catalogue map[string]Addon

// DefaultAddons are installed on every kind cluster.
var DefaultAddons = []string{"envoy-gateway", "metrics-server"}

//go:embed addons.json
var catalogueJSON []byte

// Load parses the embedded catalogue.
func Load() (Catalogue, error) {
	var c Catalogue
	if err := json.Unmarshal(catalogueJSON, &c); err != nil {
		return nil, fmt.Errorf("addons.json: %w", err)
	}
	for n, a := range c {
		a.Name = n
		c[n] = a
	}
	return c, nil
}

// Order returns names plus everything they transitively require, dependencies first, ties broken by name.
func (c Catalogue) Order(names []string) ([]Addon, error) {
	need := map[string]bool{}
	var visit func(n, from string) error
	visit = func(n, from string) error {
		if need[n] {
			return nil
		}
		a, ok := c[n]
		if !ok {
			if from != "" {
				return fmt.Errorf("unknown add-on %q (required by %s)", n, from)
			}
			return fmt.Errorf("unknown add-on %q", n)
		}
		need[n] = true
		for _, r := range a.Requires {
			if err := visit(r, n); err != nil {
				return err
			}
		}
		return nil
	}
	for _, n := range names {
		if err := visit(n, ""); err != nil {
			return nil, err
		}
	}
	// Kahn's algorithm, taking the smallest ready name each round.
	var out []Addon
	done := map[string]bool{}
	for len(out) < len(need) {
		var ready []string
		for n := range need {
			if !done[n] && !slices.ContainsFunc(c[n].Requires, func(r string) bool { return !done[r] }) {
				ready = append(ready, n)
			}
		}
		if len(ready) == 0 {
			return nil, fmt.Errorf("add-on requirements form a cycle among %v", names)
		}
		n := slices.MinFunc(ready, cmp.Compare[string])
		done[n] = true
		out = append(out, c[n])
	}
	return out, nil
}

// Install applies names (and their requirements) in order, skipping each add-on whose deployed chart version
// already matches its pin. It prints one line per add-on to progress.
func (c Catalogue) Install(ctx context.Context, r *helm.Runner, names []string, cacheDir string, progress io.Writer) error {
	list, err := c.Order(names)
	if err != nil {
		return err
	}
	for _, a := range list {
		v, ok, err := r.Installed(a.Release, a.Namespace)
		if err != nil {
			return fmt.Errorf("add-on %s: %w", a.Name, err)
		}
		if ok && v == a.Version {
			_, _ = fmt.Fprintf(progress, "add-on %s %s: already installed\n", a.Name, a.Version)
			continue
		}
		ch, err := Fetch(ctx, cacheDir, a, nil)
		if err != nil {
			return fmt.Errorf("add-on %s: %w", a.Name, err)
		}
		rel := helm.Release{Name: a.Release, Namespace: a.Namespace, Chart: ch, Values: a.Values, Wait: true, Timeout: 5 * time.Minute, CreateNamespace: true}
		if err := r.Apply(ctx, rel); err != nil {
			return fmt.Errorf("add-on %s: %w", a.Name, err)
		}
		_, _ = fmt.Fprintf(progress, "add-on %s %s: installed in %s\n", a.Name, a.Version, a.Namespace)
	}
	return nil
}
