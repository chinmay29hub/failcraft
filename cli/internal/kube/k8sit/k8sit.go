//go:build k8s

// Package k8sit is the harness every live Kubernetes test starts with. It is owner-only: it skips unless
// FAILCRAFT_K8S_IT=1 and the run is not inside Claude Code (rulings P8-4, P8-5).
package k8sit

import (
	"bytes"
	"crypto/rand"
	"encoding/hex"
	"os"
	"path/filepath"
	"testing"

	"github.com/chinmay29hub/failcraft/cli/internal/kube/kind"
)

// Env is one live test's isolated environment.
type Env struct{ Home, Cluster, Poison string }

// poison is what an ambient kubeconfig loader would find: a context no failcraft code may ever use or touch.
const poison = `apiVersion: v1
kind: Config
current-context: poison-company
clusters:
- name: poison-company
  cluster:
    server: https://10.255.255.1:443
contexts:
- name: poison-company
  context:
    cluster: poison-company
    user: poison-company
users:
- name: poison-company
  user: {}
`

type stat struct {
	exists bool
	mtime  int64 // UnixNano
	size   int64
}

func statOf(p string) stat {
	st, err := os.Stat(p) // metadata only; the file is never opened
	if err != nil {
		return stat{}
	}
	return stat{true, st.ModTime().UnixNano(), st.Size()}
}

// Setup skips unless the owner opted in, then isolates the test: temp FAILCRAFT_HOME and HOME, a poison
// KUBECONFIG, and a fresh failcraft-it-<hex> cluster name that is deleted at cleanup. Cleanup fails the test if
// the poison kubeconfig or the real ~/.kube changed, or a .kube appeared in the temp HOME.
func Setup(t *testing.T) Env {
	t.Helper()
	if os.Getenv("FAILCRAFT_K8S_IT") != "1" {
		t.Skip("set FAILCRAFT_K8S_IT=1 to run Kubernetes integration tests (owner only)")
	}
	if _, ok := os.LookupEnv("CLAUDECODE"); ok {
		t.Skip("owner-only: run from your own terminal")
	}

	realHome, err := os.UserHomeDir()
	if err != nil {
		t.Fatal(err)
	}
	dotKube := filepath.Join(realHome, ".kube")
	before := []stat{statOf(dotKube), statOf(filepath.Join(dotKube, "config"))}

	if _, ok := os.LookupEnv("DOCKER_CONFIG"); !ok {
		t.Setenv("DOCKER_CONFIG", filepath.Join(realHome, ".docker")) // keep the docker context once HOME moves
	}
	tempHome := t.TempDir()
	t.Setenv("HOME", tempHome)
	home := t.TempDir()
	t.Setenv("FAILCRAFT_HOME", home)

	poisonPath := filepath.Join(t.TempDir(), "poison.kubeconfig")
	if err := os.WriteFile(poisonPath, []byte(poison), 0o600); err != nil {
		t.Fatal(err)
	}
	t.Setenv("KUBECONFIG", poisonPath)

	b := make([]byte, 3)
	if _, err := rand.Read(b); err != nil {
		t.Fatal(err)
	}
	env := Env{Home: home, Cluster: "failcraft-it-" + hex.EncodeToString(b), Poison: poisonPath}

	t.Cleanup(func() {
		if err := kind.New(home).Delete(env.Cluster); err != nil {
			t.Errorf("delete %s: %v", env.Cluster, err)
		}
		if got, err := os.ReadFile(poisonPath); err != nil || !bytes.Equal(got, []byte(poison)) { //nolint:gosec // our temp file
			t.Errorf("the poison kubeconfig %s changed (err %v)", poisonPath, err)
		}
		if err := noDotKube(tempHome); err != nil {
			t.Error(err)
		}
		after := []stat{statOf(dotKube), statOf(filepath.Join(dotKube, "config"))}
		for i, p := range []string{dotKube, filepath.Join(dotKube, "config")} {
			if after[i] != before[i] {
				t.Errorf("%s changed during the test: before %+v, after %+v", p, before[i], after[i])
			}
		}
	})
	return env
}
