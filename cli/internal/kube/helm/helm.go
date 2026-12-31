// Package helm installs charts into failcraft's kind cluster through the Helm v4 SDK. It never builds Helm's
// pkg/cli settings, so it reads no HELM_* variable and no kubeconfig: the cluster comes from kube.Open only.
package helm

import (
	"context"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"sync"
	"time"

	"k8s.io/cli-runtime/pkg/genericclioptions"

	"helm.sh/helm/v4/pkg/action"
	"helm.sh/helm/v4/pkg/chart/common"
	chart "helm.sh/helm/v4/pkg/chart/v2"
	hkube "helm.sh/helm/v4/pkg/kube"
	kubefake "helm.sh/helm/v4/pkg/kube/fake"
	ri "helm.sh/helm/v4/pkg/release"
	release "helm.sh/helm/v4/pkg/release/v1"
	"helm.sh/helm/v4/pkg/storage"
	"helm.sh/helm/v4/pkg/storage/driver"

	"github.com/chinmay29hub/failcraft/cli/internal/kube"
)

// Helm names the owner of every field it applies after the binary (failcraft-rc4, failcraft.exe, ...), so a renamed
// or rebuilt binary would conflict with the fields its earlier run owns. One fixed name keeps upgrades working.
func init() { hkube.ManagedFieldsManager = "failcraft" }

// Runner applies releases, keeping one action.Configuration per namespace.
type Runner struct {
	newConfig func(namespace string) (*action.Configuration, error)

	mu      sync.Mutex
	configs map[string]*action.Configuration
}

// Release is one chart release to apply.
type Release struct {
	Name, Namespace string
	Chart           *chart.Chart
	Values          map[string]any
	Wait            bool
	Timeout         time.Duration
	CreateNamespace bool
}

// New returns a Runner on c, storing release records as Secrets (Helm's default driver). No registry client:
// charts arrive already fetched and digest-checked (addons.Fetch).
func New(c *kube.Cluster) *Runner {
	getter := c.RESTClientGetter()
	return &Runner{newConfig: func(ns string) (*action.Configuration, error) { return clusterConfig(getter, ns) }}
}

// clusterConfig is a Helm configuration on getter for namespace ns. Init leaves the kube client's namespace empty,
// so resources without metadata.namespace would follow the getter's (the project's) namespace: pin it to ns.
func clusterConfig(getter genericclioptions.RESTClientGetter, ns string) (*action.Configuration, error) {
	cfg := action.NewConfiguration(action.ConfigurationSetLogger(slog.DiscardHandler))
	if err := cfg.Init(getter, ns, "secret"); err != nil {
		return nil, err
	}
	kc, ok := cfg.KubeClient.(*hkube.Client)
	if !ok {
		return nil, fmt.Errorf("unexpected Helm kube client %T", cfg.KubeClient)
	}
	kc.Namespace = ns
	return cfg, nil
}

// NewMemory returns an offline Runner: Helm's in-memory release store and a fake Kubernetes client that applies
// nothing. Tests use it; it never touches a cluster.
func NewMemory() *Runner {
	return &Runner{newConfig: func(ns string) (*action.Configuration, error) {
		cfg := action.NewConfiguration(action.ConfigurationSetLogger(slog.DiscardHandler))
		mem := driver.NewMemory()
		mem.SetNamespace(ns)
		cfg.Releases = storage.Init(mem)
		cfg.KubeClient = &kubefake.PrintingKubeClient{Out: io.Discard, LogOutput: io.Discard}
		cfg.Capabilities = common.DefaultCapabilities.Copy()
		return cfg, nil
	}}
}

func (r *Runner) config(ns string) (*action.Configuration, error) {
	r.mu.Lock()
	defer r.mu.Unlock()
	if cfg, ok := r.configs[ns]; ok {
		return cfg, nil
	}
	cfg, err := r.newConfig(ns)
	if err != nil {
		return nil, fmt.Errorf("helm configuration for namespace %s: %w", ns, err)
	}
	if r.configs == nil {
		r.configs = map[string]*action.Configuration{}
	}
	r.configs[ns] = cfg
	return cfg, nil
}

func waitStrategy(wait bool) hkube.WaitStrategy {
	if wait {
		return hkube.StatusWatcherStrategy
	}
	return hkube.HookOnlyStrategy
}

// Apply upgrades rel when it has any history, and installs it otherwise. A last revision left pending by an
// interrupted run blocks every upgrade, so that release is uninstalled and installed afresh.
func (r *Runner) Apply(ctx context.Context, rel Release) error {
	cfg, err := r.config(rel.Namespace)
	if err != nil {
		return err
	}
	hist, err := cfg.Releases.History(rel.Name)
	if err != nil && !errors.Is(err, driver.ErrReleaseNotFound) {
		return fmt.Errorf("release %s: %w", rel.Name, err)
	}
	if len(hist) > 0 {
		last, err := cfg.Releases.Last(rel.Name)
		if err != nil {
			return fmt.Errorf("release %s: %w", rel.Name, err)
		}
		lr, err := v1(last)
		if err != nil {
			return err
		}
		// shortcut: a pending upgrade is also uninstalled (its deployed revision goes too); roll back instead if
		// an add-on ever holds state that a reinstall loses.
		if lr.Info != nil && lr.Info.Status.IsPending() {
			if err := r.Uninstall(ctx, rel.Name, rel.Namespace); err != nil {
				return fmt.Errorf("clear the %s revision of %s: %w", lr.Info.Status, rel.Name, err)
			}
			hist = nil
		}
	}
	if len(hist) > 0 {
		up := action.NewUpgrade(cfg)
		up.Namespace = rel.Namespace
		up.WaitStrategy = waitStrategy(rel.Wait)
		up.Timeout = rel.Timeout
		up.ResetValues = true // the catalogue's values are the whole truth
		// failcraft owns every object of its releases; an older binary applied them as another field manager.
		up.ForceConflicts = true
		if _, err := up.RunWithContext(ctx, rel.Name, rel.Chart, rel.Values); err != nil {
			return fmt.Errorf("upgrade %s: %w", rel.Name, err)
		}
		return nil
	}
	in := action.NewInstall(cfg)
	in.ReleaseName = rel.Name
	in.Namespace = rel.Namespace
	in.CreateNamespace = rel.CreateNamespace
	in.WaitStrategy = waitStrategy(rel.Wait)
	in.Timeout = rel.Timeout
	if _, err := in.RunWithContext(ctx, rel.Chart, rel.Values); err != nil {
		return fmt.Errorf("install %s: %w", rel.Name, err)
	}
	return nil
}

// Uninstall removes a release; a release that does not exist is not an error.
func (r *Runner) Uninstall(_ context.Context, name, namespace string) error {
	cfg, err := r.config(namespace)
	if err != nil {
		return err
	}
	un := action.NewUninstall(cfg)
	un.IgnoreNotFound = true
	un.WaitStrategy = hkube.HookOnlyStrategy
	if _, err := un.Run(name); err != nil && !errors.Is(err, driver.ErrReleaseNotFound) {
		return fmt.Errorf("uninstall %s: %w", name, err)
	}
	return nil
}

// Installed reports the chart version of the release's deployed revision.
func (r *Runner) Installed(name, namespace string) (chartVersion string, ok bool, err error) {
	cfg, err := r.config(namespace)
	if err != nil {
		return "", false, err
	}
	got, err := cfg.Releases.Deployed(name)
	if errors.Is(err, driver.ErrNoDeployedReleases) || errors.Is(err, driver.ErrReleaseNotFound) {
		return "", false, nil
	}
	if err != nil {
		return "", false, fmt.Errorf("release %s: %w", name, err)
	}
	rel, err := v1(got)
	if err != nil {
		return "", false, err
	}
	if rel.Chart == nil || rel.Chart.Metadata == nil {
		return "", false, fmt.Errorf("release %s has no chart metadata", name)
	}
	return rel.Chart.Metadata.Version, true, nil
}

func v1(r ri.Releaser) (*release.Release, error) {
	switch rel := r.(type) {
	case *release.Release:
		return rel, nil
	case release.Release:
		return &rel, nil
	default:
		return nil, fmt.Errorf("unsupported release type %T", r)
	}
}
