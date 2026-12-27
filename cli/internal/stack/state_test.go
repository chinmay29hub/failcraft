package stack

import (
	"encoding/hex"
	"errors"
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/chinmay29hub/failcraft/cli/internal/docker"
)

var fakeAsyncSecrets = Secrets{PGSuper: "aa", PGApp: "bb", Valkey: "cc", RabbitMQ: "dd", MySQLRoot: "ff", MySQLApp: "gg", Etcd: "hh", GateKey: strings.Repeat("ee", 32)}

func TestStateFilesArePrivate(t *testing.T) {
	home := t.TempDir()
	s := State{Sim: "flashsale", DesignID: "01-naive-rmw", Project: "failcraft-flashsale", Design: []byte(`{"boxes":[]}`), //nolint:gosec // a fake DSN
		Secrets: Secrets{PGSuper: "aa", PGApp: "bb"}, OwnPostgres: "postgres://u:pw@127.0.0.1/d", CreatedAt: time.Unix(1700000000, 0).UTC()}
	s.Secrets = fakeAsyncSecrets
	if err := SaveState(home, s); err != nil {
		t.Fatal(err)
	}
	if err := WriteCompose(home, "flashsale", []byte("{}")); err != nil {
		t.Fatal(err)
	}
	for path, want := range map[string]os.FileMode{
		filepath.Join(home, "stacks", "flashsale"):               0o700,
		filepath.Join(home, "stacks", "flashsale", "stack.json"): 0o600,
		ComposePath(home, "flashsale"):                           0o600,
	} {
		fi, err := os.Stat(path)
		if err != nil {
			t.Fatal(err)
		}
		if fi.Mode().Perm() != want {
			t.Errorf("%s: mode %o, want %o", path, fi.Mode().Perm(), want)
		}
	}
	got, err := LoadState(home, "flashsale")
	if err != nil || !reflect.DeepEqual(got, s) {
		t.Fatalf("round trip: got (%+v, %v)", got, err)
	}
	entries, _ := os.ReadDir(filepath.Join(home, "stacks", "flashsale"))
	if len(entries) != 2 {
		t.Errorf("temp files left behind: %v", entries)
	}
}

func TestLoadStateMissingIsErrNoStack(t *testing.T) {
	if _, err := LoadState(t.TempDir(), "flashsale"); !errors.Is(err, ErrNoStack) {
		t.Fatalf("err = %v", err)
	}
}

func TestSecretsGeneratedOnLoad(t *testing.T) {
	home := t.TempDir()
	s := State{Sim: "flashsale", Secrets: Secrets{PGSuper: "old-super", PGApp: "old-app", GateKey: strings.Repeat("ee", 16)}}
	if err := SaveState(home, s); err != nil {
		t.Fatal(err)
	}
	var group sync.WaitGroup
	results := make(chan Secrets, 8)
	for range 8 {
		group.Go(func() {
			got, err := LoadState(home, s.Sim)
			if err != nil {
				t.Errorf("load legacy state: %v", err)
				return
			}
			results <- got.Secrets
		})
	}
	group.Wait()
	close(results)
	persisted, err := readState(Dir(home, s.Sim), s.Sim)
	if err != nil {
		t.Fatal(err)
	}
	if persisted.Secrets.PGSuper != s.Secrets.PGSuper || persisted.Secrets.PGApp != s.Secrets.PGApp {
		t.Fatal("legacy database credentials changed")
	}
	for _, val := range []string{persisted.Secrets.Valkey, persisted.Secrets.RabbitMQ, persisted.Secrets.MySQLRoot, persisted.Secrets.MySQLApp, persisted.Secrets.Etcd} {
		if decoded, err := hex.DecodeString(val); err != nil || len(decoded) != 16 {
			t.Fatal("missing or malformed async credential")
		}
	}
	if !persisted.Secrets.gateKeyValid() {
		t.Fatal("gate key was not upgraded to 32 bytes")
	}
	for got := range results {
		if got != persisted.Secrets {
			t.Fatal("concurrent reader did not receive the persisted credentials")
		}
	}
	if got, err := LoadState(home, s.Sim); err != nil || got.Secrets != persisted.Secrets {
		t.Fatal("later load did not keep the persisted credentials")
	}
	info, err := os.Stat(filepath.Join(Dir(home, s.Sim), "stack.json"))
	if err != nil || info.Mode().Perm() != 0o600 {
		t.Fatal("upgraded state is not available with private permissions")
	}
}

func TestRemoveState(t *testing.T) {
	home := t.TempDir()
	if err := RemoveState(home, "flashsale"); err != nil { // nothing to remove is fine
		t.Fatal(err)
	}
	if err := SaveState(home, State{Sim: "flashsale"}); err != nil {
		t.Fatal(err)
	}
	if err := RemoveState(home, "flashsale"); err != nil {
		t.Fatal(err)
	}
	if _, err := LoadState(home, "flashsale"); !errors.Is(err, ErrNoStack) {
		t.Fatalf("err = %v", err)
	}
}

func TestSimNameCannotEscapeHome(t *testing.T) {
	home := t.TempDir()
	for _, sim := range []string{"../x", "a/b", "", ".."} {
		if err := SaveState(home, State{Sim: sim}); err == nil {
			t.Errorf("SaveState(%q): want an error", sim)
		}
		if _, err := LoadState(home, sim); err == nil || errors.Is(err, ErrNoStack) {
			t.Errorf("LoadState(%q): err = %v", sim, err)
		}
		if err := RemoveState(home, sim); err == nil {
			t.Errorf("RemoveState(%q): want an error", sim)
		}
	}
}

func TestProjectNameValidation(t *testing.T) {
	t.Setenv("FAILCRAFT_PROJECT", "")
	if got, err := ProjectName("flashsale"); err != nil || got != "failcraft-flashsale" {
		t.Fatalf("default: (%q, %v)", got, err)
	}
	t.Setenv("FAILCRAFT_PROJECT", "Bad Name;rm")
	if _, err := ProjectName("flashsale"); err == nil {
		t.Fatal("bad name accepted")
	}
	t.Setenv("FAILCRAFT_PROJECT", "failcraft-it")
	if got, err := ProjectName("flashsale"); err != nil || got != "failcraft-it" {
		t.Fatalf("override: (%q, %v)", got, err)
	}
	// Only failcraft's own projects: `down --purge` must never reach someone else's.
	for _, name := range []string{"myapp", "failcraft", "xfailcraft-a"} {
		t.Setenv("FAILCRAFT_PROJECT", name)
		if _, err := ProjectName("flashsale"); err == nil || !strings.Contains(err.Error(), "failcraft-") {
			t.Errorf("%q accepted (err %v)", name, err)
		}
	}
}

func TestHome(t *testing.T) {
	dir := filepath.Join(t.TempDir(), "h")
	t.Setenv("FAILCRAFT_HOME", dir)
	got, err := Home()
	if err != nil || got != dir {
		t.Fatalf("(%q, %v)", got, err)
	}
	if fi, err := os.Stat(dir); err != nil || fi.Mode().Perm() != 0o700 {
		t.Fatalf("home dir: %v %v", fi, err)
	}
}

func TestEndpoints(t *testing.T) {
	got := Endpoints([]docker.Container{
		{Service: "pg", Publishers: []docker.Publisher{
			{URL: "0.0.0.0", TargetPort: 5432, PublishedPort: 55001, Protocol: "tcp"},
			{URL: "::", TargetPort: 5432, PublishedPort: 55001, Protocol: "tcp"},
		}},
		{Service: "lb", Publishers: []docker.Publisher{{URL: "127.0.0.1", TargetPort: 8080, PublishedPort: 55002}, {TargetPort: 9000}}},
		{Service: "unpublished"},
	})
	want := map[string]map[int]string{"pg": {5432: "127.0.0.1:55001"}, "lb": {8080: "127.0.0.1:55002"}}
	if !reflect.DeepEqual(got, want) {
		t.Fatalf("got %v, want %v", got, want)
	}
}

func TestLoadStateCorruptIsDistinct(t *testing.T) {
	home := t.TempDir()
	if err := WriteCompose(home, "flashsale", []byte("{}")); err != nil { // makes the directory
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(Dir(home, "flashsale"), "stack.json"), []byte("{oops"), 0o600); err != nil {
		t.Fatal(err)
	}
	if _, err := LoadState(home, "flashsale"); !errors.Is(err, ErrCorruptState) || errors.Is(err, ErrNoStack) {
		t.Fatalf("err = %v", err)
	}
	if _, err := LoadState(home, "../x"); err == nil || errors.Is(err, ErrCorruptState) {
		t.Fatalf("an invalid sim name must stay a hard error: %v", err)
	}
}

func TestKubeStateAndManifests(t *testing.T) {
	home := t.TempDir()
	s := State{Sim: "flashsale", Project: "failcraft-flashsale", Design: []byte(`{}`), Target: "k8s", Secrets: fakeAsyncSecrets,
		Kube: &KubeState{Cluster: "failcraft-flashsale", Namespace: "failcraft-flashsale", Profile: "lean", EntryPort: 41000, Addons: []string{"envoy-gateway", "metrics-server"}}}
	if err := SaveState(home, s); err != nil {
		t.Fatal(err)
	}
	if got, err := LoadState(home, "flashsale"); err != nil || !reflect.DeepEqual(got, s) {
		t.Fatalf("round trip: got (%+v, %v)", got, err)
	}
	if err := WriteManifests(home, "flashsale", []byte("kind: Deployment\n")); err != nil {
		t.Fatal(err)
	}
	path := filepath.Join(Dir(home, "flashsale"), "manifests.yaml")
	if fi, err := os.Stat(path); err != nil || fi.Mode().Perm() != 0o600 {
		t.Fatalf("manifests.yaml: %v %v", fi, err)
	}
	if err := WriteManifests(home, "../x", nil); err == nil {
		t.Fatal("WriteManifests accepted an invalid sim")
	}
	if err := RemoveState(home, "flashsale"); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(path); !os.IsNotExist(err) {
		t.Fatalf("manifests.yaml survived RemoveState: %v", err)
	}
}
