//go:build k8s

// Owner-only: creates a real kind cluster. Automation never runs this file (ruling P8-4).
package kind_test

import (
	"errors"
	"os"
	"slices"
	"testing"

	"github.com/chinmay29hub/failcraft/cli/internal/kube"
	"github.com/chinmay29hub/failcraft/cli/internal/kube/k8sit"
	"github.com/chinmay29hub/failcraft/cli/internal/kube/kind"
	metav1 "k8s.io/apimachinery/pkg/apis/meta/v1"
)

func TestKindLifecycle(t *testing.T) {
	env := k8sit.Setup(t)
	m := kind.New(env.Home)
	port, err := kind.FreePort()
	if err != nil {
		t.Fatal(err)
	}
	created, err := m.Ensure(t.Context(), kind.Spec{Cluster: env.Cluster, Profile: "lean", EntryHostPort: port})
	if err != nil || !created {
		t.Fatalf("Ensure: created=%v err=%v", created, err)
	}
	path, err := kube.KubeconfigPath(env.Home, env.Cluster)
	if err != nil {
		t.Fatal(err)
	}
	st, err := os.Stat(path)
	if err != nil {
		t.Fatal(err)
	}
	if st.Mode().Perm() != 0o600 {
		t.Fatalf("kubeconfig mode %v", st.Mode().Perm())
	}

	c, err := kube.Open(t.Context(), env.Home, env.Cluster, "default", m.Live)
	if err != nil {
		t.Fatal(err)
	}
	nodes, err := c.Client.CoreV1().Nodes().List(t.Context(), metav1.ListOptions{})
	if err != nil {
		t.Fatal(err)
	}
	if len(nodes.Items) != 1 {
		t.Fatalf("%d nodes, want 1", len(nodes.Items))
	}

	if err := m.Delete(env.Cluster); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(path); !errors.Is(err, os.ErrNotExist) {
		t.Fatalf("kubeconfig still there: %v", err)
	}
	names, err := m.P.List()
	if err != nil {
		t.Fatal(err)
	}
	if slices.Contains(names, env.Cluster) {
		t.Fatalf("kind still lists %s", env.Cluster)
	}
}
