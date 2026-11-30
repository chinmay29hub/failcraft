// Command pin-charts pins every add-on in addons.json: it resolves the chart version (an exact version or a
// semver range such as 1.10.x), records the chart .tgz source and sha256, and renders the chart client-only
// with the add-on's values to record its images. It reaches public HTTPS chart repos and OCI registries
// anonymously (ruling P8-3) and never loads a kubeconfig: the render uses a fake KubeClient.
//
// Usage: go run ./cmd/pin-charts [-only name]
package main

import (
	"bytes"
	"context"
	"encoding/json"
	"flag"
	"fmt"
	"io"
	"log/slog"
	"maps"
	"net/url"
	"os"
	"os/signal"
	"path/filepath"
	"regexp"
	"slices"
	"strings"
	"time"

	"github.com/google/go-containerregistry/pkg/name"
	"github.com/google/go-containerregistry/pkg/v1/remote"
	"helm.sh/helm/v4/pkg/action"
	chart "helm.sh/helm/v4/pkg/chart/v2"
	"helm.sh/helm/v4/pkg/chart/v2/loader"
	kubefake "helm.sh/helm/v4/pkg/kube/fake"
	release "helm.sh/helm/v4/pkg/release/v1"
	repo "helm.sh/helm/v4/pkg/repo/v1"
	"helm.sh/helm/v4/pkg/storage"
	"helm.sh/helm/v4/pkg/storage/driver"
	"sigs.k8s.io/yaml"

	"github.com/chinmay29hub/failcraft/cli/internal/addons"
)

const maxIndexBytes = 256 << 20

// imageRE is the plan's pattern with [ \t]* after "image:" instead of \s*: \s* crossed the newline after a CRD
// schema's `image:` property and captured the next line's key.
var imageRE = regexp.MustCompile(`(?m)^\s*-?\s*image:[ \t]*"?([^"\s]+)`)

func main() {
	only := flag.String("only", "", "pin only this add-on")
	file := flag.String("file", filepath.FromSlash("internal/addons/addons.json"), "addons.json to rewrite")
	flag.Parse()
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt)
	defer stop()
	ctx, cancel := context.WithTimeout(ctx, 15*time.Minute)
	defer cancel()
	if err := pin(ctx, *file, *only); err != nil {
		fmt.Fprintln(os.Stderr, "pin-charts:", err)
		os.Exit(1)
	}
}

func pin(ctx context.Context, file, only string) error {
	data, err := os.ReadFile(file) //nolint:gosec // developer tool, path from a flag
	if err != nil {
		return err
	}
	var cat addons.Catalogue
	if err := json.Unmarshal(data, &cat); err != nil {
		return fmt.Errorf("%s: %w", file, err)
	}
	if only != "" {
		if _, ok := cat[only]; !ok {
			return fmt.Errorf("unknown add-on %q", only)
		}
	}
	for _, n := range slices.Sorted(maps.Keys(cat)) {
		if only != "" && n != only {
			continue
		}
		a := cat[n]
		_, _ = fmt.Fprintf(os.Stderr, "pinning %s (%s %s)\n", n, a.Chart, a.Version)
		tgz, err := locate(ctx, &a)
		if err != nil {
			return fmt.Errorf("%s: %w", n, err)
		}
		a.SHA256 = addons.Sum(tgz)
		ch, err := loader.LoadArchive(bytes.NewReader(tgz))
		if err != nil {
			return fmt.Errorf("%s: %w", n, err)
		}
		for _, k := range missingKeys(a.Values, ch.Values, "") {
			_, _ = fmt.Fprintf(os.Stderr, "  warning: %s: values key %s is not in the chart's values.yaml\n", n, k)
		}
		if a.Images, err = images(ctx, ch, a); err != nil {
			return fmt.Errorf("%s: render: %w", n, err)
		}
		_, _ = fmt.Fprintf(os.Stderr, "  %s %s (app %s) sha256 %s, %d images\n", a.Chart, a.Version, ch.Metadata.AppVersion, a.SHA256, len(a.Images))
		cat[n] = a
	}
	return write(file, cat)
}

// locate resolves a.Version to an exact chart version, sets a.Version and a.Source, and returns the chart .tgz.
func locate(ctx context.Context, a *addons.Addon) ([]byte, error) {
	if base, ok := strings.CutPrefix(a.Repo, "oci://"); ok {
		return locateOCI(ctx, a, base)
	}
	if !strings.HasPrefix(a.Repo, "https://") {
		return nil, fmt.Errorf("repo %q must be https:// or oci://", a.Repo)
	}
	base := strings.TrimSuffix(a.Repo, "/") + "/"
	raw, err := addons.GetHTTPS(ctx, base+"index.yaml", nil, maxIndexBytes)
	if err != nil {
		return nil, err
	}
	var idx repo.IndexFile
	if err := yaml.Unmarshal(raw, &idx); err != nil {
		return nil, fmt.Errorf("%sindex.yaml: %w", base, err)
	}
	idx.SortEntries()
	cv, err := idx.Get(a.Chart, a.Version)
	if err != nil {
		return nil, err
	}
	if len(cv.URLs) == 0 {
		return nil, fmt.Errorf("%s %s has no download URL", a.Chart, cv.Version)
	}
	baseURL, err := url.Parse(base)
	if err != nil {
		return nil, err
	}
	u, err := baseURL.Parse(cv.URLs[0])
	if err != nil {
		return nil, err
	}
	a.Version, a.Source = cv.Version, u.String()
	return addons.GetHTTPS(ctx, a.Source, nil, addons.MaxChartBytes)
}

func locateOCI(ctx context.Context, a *addons.Addon, base string) ([]byte, error) {
	r, err := name.NewRepository(strings.TrimSuffix(base, "/") + "/" + a.Chart)
	if err != nil {
		return nil, err
	}
	opts := []remote.Option{remote.WithContext(ctx)} // anonymous: no keychain (P8-3)
	tags, err := remote.List(r, opts...)
	if err != nil {
		return nil, err
	}
	// Reuse Helm's version selection: an index whose entries are the tags.
	idx := repo.NewIndexFile()
	for _, t := range tags {
		idx.Entries[a.Chart] = append(idx.Entries[a.Chart], &repo.ChartVersion{Metadata: &chart.Metadata{Name: a.Chart, Version: t}})
	}
	idx.SortEntries()
	cv, err := idx.Get(a.Chart, a.Version)
	if err != nil {
		return nil, err
	}
	desc, err := remote.Head(r.Tag(cv.Version), opts...)
	if err != nil {
		return nil, err
	}
	tgz, err := addons.ChartLayerOf(r.Digest(desc.Digest.String()), opts...)
	if err != nil {
		return nil, err
	}
	a.Version, a.Source = cv.Version, "oci://"+strings.TrimSuffix(base, "/")+"/"+a.Chart+"@"+desc.Digest.String()
	return tgz, nil
}

// missingKeys lists the dotted paths of vals that the chart's own values do not define.
func missingKeys(vals, chartVals map[string]any, prefix string) []string {
	var out []string
	for _, k := range slices.Sorted(maps.Keys(vals)) {
		cv, ok := chartVals[k]
		if !ok {
			out = append(out, prefix+k)
			continue
		}
		sub, isMap := vals[k].(map[string]any)
		csub, cIsMap := cv.(map[string]any)
		if isMap && cIsMap {
			out = append(out, missingKeys(sub, csub, prefix+k+".")...)
		}
	}
	return out
}

// images renders the chart client-only (no cluster, no kubeconfig) and returns its sorted, unique image refs.
func images(ctx context.Context, ch *chart.Chart, a addons.Addon) ([]string, error) {
	cfg := action.NewConfiguration(action.ConfigurationSetLogger(slog.DiscardHandler))
	cfg.Releases = storage.Init(driver.NewMemory())
	cfg.KubeClient = &kubefake.PrintingKubeClient{Out: io.Discard, LogOutput: io.Discard}
	in := action.NewInstall(cfg)
	in.DryRunStrategy = action.DryRunClient
	in.ReleaseName = a.Release
	in.Namespace = a.Namespace
	vals := a.Values
	if vals == nil {
		vals = map[string]any{}
	}
	got, err := in.RunWithContext(ctx, ch, vals)
	if err != nil {
		return nil, err
	}
	rel, ok := got.(*release.Release)
	if !ok {
		return nil, fmt.Errorf("unexpected release type %T", got)
	}
	var all strings.Builder
	all.WriteString(rel.Manifest)
	for _, h := range rel.Hooks {
		all.WriteString("\n" + h.Manifest)
	}
	return imageRefs(all.String()), nil
}

// imageRefs returns the sorted, unique image refs in rendered manifests.
func imageRefs(manifests string) []string {
	set := map[string]bool{}
	for _, m := range imageRE.FindAllStringSubmatch(manifests, -1) {
		if !strings.Contains(m[1], "{{") { // a template embedded in a ConfigMap, not an image
			set[m[1]] = true
		}
	}
	return slices.Sorted(maps.Keys(set))
}

// write rewrites file with sorted keys at every level, 2-space indentation and a final newline.
func write(file string, cat addons.Catalogue) error {
	for n, a := range cat {
		if a.Images == nil {
			a.Images = []string{}
		}
		if a.Requires == nil {
			a.Requires = []string{}
		}
		if a.Values == nil {
			a.Values = map[string]any{}
		}
		cat[n] = a
	}
	raw, err := json.Marshal(cat)
	if err != nil {
		return err
	}
	var generic any // struct fields marshal in declaration order; maps marshal sorted
	if err := json.Unmarshal(raw, &generic); err != nil {
		return err
	}
	var buf bytes.Buffer
	enc := json.NewEncoder(&buf)
	enc.SetIndent("", "  ")
	if err := enc.Encode(generic); err != nil {
		return err
	}
	return os.WriteFile(file, buf.Bytes(), 0o644) //nolint:gosec // checked-in source file
}
