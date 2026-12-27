// Package kind creates, reuses and deletes failcraft's own kind clusters. Every cluster is named failcraft-*,
// and its kubeconfig lives only at <FAILCRAFT_HOME>/kube/<cluster>.kubeconfig.
package kind

import (
	"bytes"
	"context"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"slices"
	"time"

	"github.com/chinmay29hub/failcraft/cli/internal/kube"
	"sigs.k8s.io/kind/pkg/cluster"
	"sigs.k8s.io/kind/pkg/cluster/nodeutils"
)

// Provider is the part of kind failcraft uses; tests inject a fake.
type Provider interface {
	Create(name string, config []byte, kubeconfigPath string) error
	Delete(name, kubeconfigPath string) error
	List() ([]string, error)
	KubeConfig(name string) ([]byte, error)
	LoadImage(name string, archive []byte) error
}

// realProvider is the only code that calls the kind library.
type realProvider struct {
	home string
	p    *cluster.Provider
}

// own refuses an empty kubeconfig path (kind would fall back to ~/.kube/config) and any path but our own
// (ruling P8-7).
func (r realProvider) own(name, path string) error {
	want, err := kube.KubeconfigPath(r.home, name)
	if err != nil {
		return err
	}
	if path == "" || filepath.Clean(path) != want {
		return fmt.Errorf("%w: kind may write only %s for cluster %s, not %q", kube.ErrRefused, want, name, path)
	}
	return nil
}

func (r realProvider) Create(name string, config []byte, kubeconfigPath string) error {
	if err := r.own(name, kubeconfigPath); err != nil {
		return err
	}
	return r.p.Create(name,
		cluster.CreateWithRawConfig(config),
		cluster.CreateWithKubeconfigPath(kubeconfigPath),
		cluster.CreateWithWaitForReady(3*time.Minute),
		cluster.CreateWithDisplayUsage(false),
		cluster.CreateWithDisplaySalutation(false),
	)
}

func (r realProvider) Delete(name, kubeconfigPath string) error {
	if err := r.own(name, kubeconfigPath); err != nil {
		return err
	}
	return r.p.Delete(name, kubeconfigPath)
}

func (r realProvider) List() ([]string, error) { return r.p.List() }

func (r realProvider) KubeConfig(name string) ([]byte, error) {
	s, err := r.p.KubeConfig(name, false)
	return []byte(s), err
}

func (r realProvider) LoadImage(name string, archive []byte) error {
	nodes, err := r.p.ListInternalNodes(name)
	if err != nil {
		return err
	}
	if len(nodes) == 0 {
		return fmt.Errorf("kind cluster %s has no nodes", name)
	}
	for _, n := range nodes {
		if err := nodeutils.LoadImageArchive(n, bytes.NewReader(archive)); err != nil {
			return fmt.Errorf("load image into %s: %w", n.String(), err)
		}
	}
	return nil
}

// Manager manages failcraft's kind clusters; Home is FAILCRAFT_HOME.
type Manager struct {
	P    Provider
	Home string
}

// New returns a manager backed by kind's Docker provider.
func New(home string) *Manager {
	return &Manager{P: realProvider{home: home, p: cluster.NewProvider(cluster.ProviderWithDocker())}, Home: home}
}

// Exists reports whether kind has a cluster named name.
func (m *Manager) Exists(name string) (bool, error) {
	names, err := m.P.List()
	if err != nil {
		return false, fmt.Errorf("list kind clusters: %w", err)
	}
	return slices.Contains(names, name), nil
}

// Ensure creates the cluster unless it already exists with its kubeconfig; created reports which.
func (m *Manager) Ensure(ctx context.Context, s Spec) (created bool, err error) {
	if err := kube.ValidateName(s.Cluster); err != nil {
		return false, err
	}
	path, err := kube.KubeconfigPath(m.Home, s.Cluster)
	if err != nil {
		return false, err
	}
	exists, err := m.Exists(s.Cluster)
	if err != nil {
		return false, err
	}
	if exists {
		if _, err := os.Stat(path); err != nil {
			return false, fmt.Errorf("cluster %s exists but its kubeconfig is gone: run failcraft down --purge", s.Cluster)
		}
		return false, nil
	}
	cfg, err := Config(s)
	if err != nil {
		return false, err
	}
	if err := ctx.Err(); err != nil {
		return false, err
	}
	if err := m.P.Create(s.Cluster, cfg, path); err != nil {
		return false, fmt.Errorf("create kind cluster %s: %w", s.Cluster, err)
	}
	if err := os.Chmod(path, 0o600); err != nil {
		return true, err
	}
	return true, nil
}

// Delete deletes one of failcraft's clusters and its kubeconfig. A missing cluster is not an error.
func (m *Manager) Delete(name string) error {
	if err := kube.ValidateName(name); err != nil {
		return err
	}
	exists, err := m.Exists(name)
	if err != nil || !exists {
		return err
	}
	path, err := kube.KubeconfigPath(m.Home, name)
	if err != nil {
		return err
	}
	if err := m.P.Delete(name, path); err != nil {
		return fmt.Errorf("delete kind cluster %s: %w", name, err)
	}
	if err := os.Remove(path); err != nil && !errors.Is(err, os.ErrNotExist) {
		return err
	}
	return nil
}

// Live is kind's own kubeconfig for one of failcraft's existing clusters (a kube.LiveKubeconfig).
func (m *Manager) Live(name string) ([]byte, error) {
	if err := kube.ValidateName(name); err != nil {
		return nil, err
	}
	exists, err := m.Exists(name)
	if err != nil {
		return nil, err
	}
	if !exists {
		return nil, fmt.Errorf("%w: kind has no cluster %s", kube.ErrRefused, name)
	}
	return m.P.KubeConfig(name)
}

// LoadImage loads a `docker save` archive into every node of one of failcraft's clusters.
func (m *Manager) LoadImage(name string, archive []byte) error {
	if err := kube.ValidateName(name); err != nil {
		return err
	}
	return m.P.LoadImage(name, archive)
}
