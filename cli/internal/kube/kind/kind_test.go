package kind

import (
	"bytes"
	"errors"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"

	"github.com/chinmay29hub/failcraft/cli/internal/kube"
)

// fakeProvider records every mutating or reading call except List, and writes the kubeconfig on Create like kind.
type fakeProvider struct {
	clusters []string
	calls    []string
	config   []byte
}

func (f *fakeProvider) Create(name string, config []byte, path string) error {
	f.calls = append(f.calls, "create "+name+" "+path)
	f.config = config
	f.clusters = append(f.clusters, name)
	return os.WriteFile(path, []byte("kubeconfig"), 0o644) //nolint:gosec // kind writes 0644; Ensure must fix it
}

func (f *fakeProvider) Delete(name, path string) error {
	f.calls = append(f.calls, "delete "+name+" "+path)
	return nil
}

func (f *fakeProvider) List() ([]string, error) { return f.clusters, nil }

func (f *fakeProvider) KubeConfig(name string) ([]byte, error) {
	f.calls = append(f.calls, "kubeconfig "+name)
	return []byte("live"), nil
}

func (f *fakeProvider) LoadImage(name string, archive []byte) error {
	f.calls = append(f.calls, "load "+name+" "+string(archive))
	return nil
}

// newManager points HOME at a temp dir (so the ~/.kube guard never looks at the real one) and returns a manager
// over f with its own temp FAILCRAFT_HOME.
func newManager(t *testing.T, f *fakeProvider) *Manager {
	t.Helper()
	t.Setenv("HOME", t.TempDir())
	return &Manager{P: f, Home: t.TempDir()}
}

var spec = Spec{Cluster: "failcraft-flashsale", Profile: "lean", EntryHostPort: 41234}

func TestEnsureCreatesWithIsolatedKubeconfig(t *testing.T) {
	f := &fakeProvider{}
	m := newManager(t, f)
	created, err := m.Ensure(t.Context(), spec)
	if err != nil || !created {
		t.Fatalf("created=%v err=%v", created, err)
	}
	path := filepath.Join(m.Home, "kube", "failcraft-flashsale.kubeconfig")
	if !slices.Equal(f.calls, []string{"create failcraft-flashsale " + path}) {
		t.Fatalf("calls %v", f.calls)
	}
	want, _ := Config(spec)
	if !bytes.Equal(f.config, want) {
		t.Fatalf("config\n%s\nwant\n%s", f.config, want)
	}
	st, err := os.Stat(path)
	if err != nil {
		t.Fatal(err)
	}
	if st.Mode().Perm() != 0o600 {
		t.Fatalf("mode %v", st.Mode().Perm())
	}
}

func TestEnsureReusesExisting(t *testing.T) {
	f := &fakeProvider{clusters: []string{"failcraft-flashsale"}}
	m := newManager(t, f)
	path, err := kube.KubeconfigPath(m.Home, spec.Cluster)
	if err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(path, []byte("kubeconfig"), 0o600); err != nil {
		t.Fatal(err)
	}
	created, err := m.Ensure(t.Context(), spec)
	if err != nil || created || len(f.calls) != 0 {
		t.Fatalf("created=%v err=%v calls=%v", created, err, f.calls)
	}
}

func TestEnsureExistingWithoutKubeconfig(t *testing.T) {
	f := &fakeProvider{clusters: []string{"failcraft-flashsale"}}
	m := newManager(t, f)
	_, err := m.Ensure(t.Context(), spec)
	if err == nil || !strings.Contains(err.Error(), "failcraft down --purge") {
		t.Fatalf("err = %v", err)
	}
	if len(f.calls) != 0 {
		t.Fatalf("calls %v", f.calls)
	}
}

func TestEnsureRefusesForeignNames(t *testing.T) {
	for _, name := range []string{"kind", "dev", "failcraft"} {
		f := &fakeProvider{}
		m := newManager(t, f)
		s := spec
		s.Cluster = name
		if _, err := m.Ensure(t.Context(), s); !errors.Is(err, kube.ErrRefused) {
			t.Errorf("Ensure(%q) err = %v", name, err)
		}
		if len(f.calls) != 0 {
			t.Errorf("Ensure(%q) calls %v", name, f.calls)
		}
	}
}

func TestDeleteOnlyOwnClusters(t *testing.T) {
	f := &fakeProvider{clusters: []string{"kind", "failcraft-flashsale"}}
	m := newManager(t, f)
	if err := m.Delete("kind"); !errors.Is(err, kube.ErrRefused) {
		t.Fatalf("Delete(kind) err = %v", err)
	}
	if len(f.calls) != 0 {
		t.Fatalf("Delete(kind) calls %v", f.calls)
	}

	path, err := kube.KubeconfigPath(m.Home, "failcraft-flashsale")
	if err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(path, []byte("kubeconfig"), 0o600); err != nil {
		t.Fatal(err)
	}
	if err := m.Delete("failcraft-flashsale"); err != nil {
		t.Fatal(err)
	}
	if !slices.Equal(f.calls, []string{"delete failcraft-flashsale " + path}) {
		t.Fatalf("calls %v", f.calls)
	}
	if _, err := os.Stat(path); !errors.Is(err, os.ErrNotExist) {
		t.Fatalf("kubeconfig still there: %v", err)
	}

	f.calls = nil
	if err := m.Delete("failcraft-gone"); err != nil || len(f.calls) != 0 {
		t.Fatalf("Delete(failcraft-gone) err=%v calls=%v", err, f.calls)
	}
}

func TestLiveRefusesUnknown(t *testing.T) {
	f := &fakeProvider{clusters: []string{"dev", "failcraft-flashsale"}}
	m := newManager(t, f)
	for _, name := range []string{"failcraft-gone", "dev"} {
		if _, err := m.Live(name); !errors.Is(err, kube.ErrRefused) {
			t.Errorf("Live(%q) err = %v", name, err)
		}
	}
	if len(f.calls) != 0 {
		t.Fatalf("calls %v", f.calls)
	}
	got, err := m.Live("failcraft-flashsale")
	if err != nil || string(got) != "live" {
		t.Fatalf("Live = %q, %v", got, err)
	}
}

func TestLoadImageRefusesForeignNames(t *testing.T) {
	f := &fakeProvider{}
	m := newManager(t, f)
	if err := m.LoadImage("kind", []byte("tar")); !errors.Is(err, kube.ErrRefused) || len(f.calls) != 0 {
		t.Fatalf("err=%v calls=%v", err, f.calls)
	}
	if err := m.LoadImage("failcraft-flashsale", []byte("tar")); err != nil {
		t.Fatal(err)
	}
	if !slices.Equal(f.calls, []string{"load failcraft-flashsale tar"}) {
		t.Fatalf("calls %v", f.calls)
	}
}

// A nil kind provider panics if touched, so passing proves kind is never called (ruling P8-7).
func TestRealProviderRefusesForeignKubeconfigPath(t *testing.T) {
	t.Setenv("HOME", t.TempDir())
	home := t.TempDir()
	r := realProvider{home: home}
	own, err := kube.KubeconfigPath(home, "failcraft-x")
	if err != nil {
		t.Fatal(err)
	}
	cases := []struct{ name, path string }{
		{"failcraft-x", ""},
		{"failcraft-x", filepath.Join(t.TempDir(), "config")},
		{"failcraft-x", filepath.Join(home, "kube", "failcraft-y.kubeconfig")},
		{"kind", own},
	}
	for _, tc := range cases {
		if err := r.Create(tc.name, []byte("cfg"), tc.path); !errors.Is(err, kube.ErrRefused) {
			t.Errorf("Create(%q, %q) err = %v", tc.name, tc.path, err)
		}
		if err := r.Delete(tc.name, tc.path); !errors.Is(err, kube.ErrRefused) {
			t.Errorf("Delete(%q, %q) err = %v", tc.name, tc.path, err)
		}
	}
}
