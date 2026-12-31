package main

import (
	"bytes"
	"context"
	"fmt"
	"net/http"
	"net/url"
	"os"
	"path/filepath"
	"regexp"
	"slices"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/jackc/pgx/v5"

	appsv1 "k8s.io/api/apps/v1"
	corev1 "k8s.io/api/core/v1"
	storagev1 "k8s.io/api/storage/v1"
	"k8s.io/apimachinery/pkg/api/resource"
	metav1 "k8s.io/apimachinery/pkg/apis/meta/v1"
	"k8s.io/apimachinery/pkg/runtime"
	"k8s.io/client-go/kubernetes/fake"

	chart "helm.sh/helm/v4/pkg/chart/v2"

	"github.com/chinmay29hub/failcraft/cli/internal/addons"
	"github.com/chinmay29hub/failcraft/cli/internal/assets"
	"github.com/chinmay29hub/failcraft/cli/internal/faults"
	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
	"github.com/chinmay29hub/failcraft/cli/internal/kube"
	"github.com/chinmay29hub/failcraft/cli/internal/kube/helm"
	realrun "github.com/chinmay29hub/failcraft/cli/internal/run"
	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

// fakeKind is a kind provider that records every call in calls; Create, Delete and LoadImage also go to ev.
type fakeKind struct {
	clusters []string
	calls    []string
	ev       func(string)
}

func (f *fakeKind) event(s string) {
	f.calls = append(f.calls, s)
	if f.ev != nil {
		f.ev(s)
	}
}

func (f *fakeKind) Create(name string, _ []byte, path string) error {
	f.event("kind.Create")
	f.clusters = append(f.clusters, name)
	return os.WriteFile(path, []byte("kubeconfig"), 0o600)
}

func (f *fakeKind) Delete(name, path string) error {
	f.event("kind.Delete " + name + " " + path)
	f.clusters = slices.DeleteFunc(f.clusters, func(c string) bool { return c == name })
	return nil
}

func (f *fakeKind) List() ([]string, error) {
	f.calls = append(f.calls, "list")
	return f.clusters, nil
}

func (f *fakeKind) KubeConfig(name string) ([]byte, error) {
	f.calls = append(f.calls, "kubeconfig "+name)
	return []byte("live"), nil
}

func (f *fakeKind) LoadImage(string, []byte) error {
	f.event("kind.LoadImage")
	return nil
}

const (
	testCluster  = "failcraft-flashsale"
	fakeForward  = "127.0.0.1:15999"
	fakeAPIBase  = "https://127.0.0.1:6443"
	installedRel = "release " + testCluster + "/" + testCluster
)

// kubeEnv is a lifeEnv with a fake kind provider, a fake-clientset cluster, a memory Helm runner (the default
// add-ons already at their pins, so nothing is fetched) and a fake port-forward. events is the ordered log of
// what changed; state and release markers are added as soon as the next event sees them.
type kubeEnv struct {
	*lifeEnv
	kind      *fakeKind
	runner    *helm.Runner
	events    []string
	openErr   error
	objects   func(ns string) []runtime.Object // the fake cluster's objects; default clusterObjects
	helmCalls int
	mu        sync.Mutex // guards stops/events: forwards and relays run on their own goroutines
	stops     int
	sawState  bool
	sawRel    bool
}

var addonLine = regexp.MustCompile(`^add-on (\S+) \S+: already installed$`)

// lineWriter passes writes to w and hands each complete line to fn.
type lineWriter struct {
	w    *bytes.Buffer
	buf  []byte
	line func(string)
}

func (l *lineWriter) Write(p []byte) (int, error) {
	l.w.Write(p)
	l.buf = append(l.buf, p...)
	for {
		i := bytes.IndexByte(l.buf, '\n')
		if i < 0 {
			return len(p), nil
		}
		l.line(string(l.buf[:i]))
		l.buf = l.buf[i+1:]
	}
}

func newKubeEnv(t *testing.T) *kubeEnv {
	t.Helper()
	t.Setenv("HOME", t.TempDir()) // the ~/.kube guard looks at $HOME; never the real one
	e := &kubeEnv{lifeEnv: newLifeEnv(t), runner: helm.NewMemory(), objects: clusterObjects}
	e.kind = &fakeKind{ev: e.ev}
	e.a.kube.kind = e.kind
	e.a.errOut = &lineWriter{w: e.errOut, line: func(s string) {
		if m := addonLine.FindStringSubmatch(s); m != nil {
			e.ev("addon " + m[1])
		}
	}}
	e.docker.hook = func(args []string) {
		if len(args) > 2 && args[0] == "image" && args[1] == "save" {
			e.ev("docker image save " + args[2])
		}
	}
	e.a.kube.open = func(_ context.Context, home, cluster, ns string, _ kube.LiveKubeconfig) (*kube.Cluster, error) {
		e.ev("open")
		if e.openErr != nil {
			return nil, e.openErr
		}
		return &kube.Cluster{Name: cluster, Namespace: ns, Kubeconfig: filepath.Join(home, "kube", cluster+".kubeconfig"),
			Client: fake.NewClientset(e.objects(ns)...), HTTP: &http.Client{}, APIBase: fakeAPIBase}, nil
	}
	e.a.kube.helm = func(*kube.Cluster) *helm.Runner {
		e.helmCalls++
		return e.runner
	}
	e.a.kube.forward = func(_ context.Context, _ *kube.Cluster, pod string, port int) (string, func(), error) {
		e.ev(fmt.Sprintf("forward %s:%d", pod, port))
		return fakeForward, func() { e.mu.Lock(); e.stops++; e.mu.Unlock() }, nil
	}
	e.a.kube.connect = func(_ context.Context, dsn string) (*pgx.Conn, error) {
		u, err := url.Parse(dsn)
		if err != nil {
			return nil, err
		}
		e.ev("connect " + u.Host)
		return nil, nil // nothing in these tests queries the database
	}
	e.a.migrate = func(_ context.Context, dsn, _ string) error {
		u, err := url.Parse(dsn)
		if err != nil {
			return err
		}
		e.ev("migrate host " + u.Host + " user " + u.User.Username())
		return nil
	}
	cat, err := addons.Load()
	if err != nil {
		t.Fatal(err)
	}
	for _, n := range addons.DefaultAddons {
		a := cat[n]
		ch := &chart.Chart{Metadata: &chart.Metadata{APIVersion: "v2", Name: a.Chart, Version: a.Version}}
		if err := e.runner.Apply(t.Context(), helm.Release{Name: a.Release, Namespace: a.Namespace, Chart: ch}); err != nil {
			t.Fatal(err)
		}
	}
	return e
}

func (e *kubeEnv) ev(s string) {
	e.mu.Lock()
	defer e.mu.Unlock()
	e.mark()
	e.events = append(e.events, s)
}

// mark logs the k8s state file and our release the first time they exist.
func (e *kubeEnv) mark() {
	if st, err := stack.LoadState(e.home, "flashsale"); !e.sawState && err == nil && st.Target == "k8s" {
		e.sawState = true
		e.events = append(e.events, "state(Target k8s)")
	}
	if _, ok, _ := e.runner.Installed(testCluster, testCluster); !e.sawRel && ok {
		e.sawRel = true
		e.events = append(e.events, installedRel)
	}
}

// clusterObjects is a healthy kind cluster with a ready postgres pod.
func clusterObjects(ns string) []runtime.Object {
	one := int32(1)
	ready := []corev1.PodCondition{{Type: corev1.PodReady, Status: corev1.ConditionTrue}}
	return []runtime.Object{
		&storagev1.StorageClass{ObjectMeta: metav1.ObjectMeta{Name: "standard",
			Annotations: map[string]string{"storageclass.kubernetes.io/is-default-class": "true"}}},
		&corev1.Node{ObjectMeta: metav1.ObjectMeta{Name: "n"},
			Status: corev1.NodeStatus{Allocatable: corev1.ResourceList{corev1.ResourceMemory: resource.MustParse("8Gi")}}},
		&appsv1.StatefulSet{ObjectMeta: metav1.ObjectMeta{Name: "pg", Namespace: ns, Generation: 1},
			Spec:   appsv1.StatefulSetSpec{Replicas: &one},
			Status: appsv1.StatefulSetStatus{ObservedGeneration: 1, ReadyReplicas: 1}},
		&corev1.Pod{ObjectMeta: metav1.ObjectMeta{Name: "pg-0", Namespace: ns, Labels: map[string]string{"app.kubernetes.io/name": "pg"}},
			Status: corev1.PodStatus{Phase: corev1.PodRunning, Conditions: ready}},
	}
}

func (e *kubeEnv) up(t *testing.T, extra ...string) int {
	t.Helper()
	return run(append([]string{"up", "flashsale", "--target", "k8s", "--yes", "--no-ui"}, extra...), e.a)
}

func (e *kubeEnv) kubeconfig() string {
	return filepath.Join(e.home, "kube", testCluster+".kubeconfig")
}

func TestUpK8sOrder(t *testing.T) {
	e := newKubeEnv(t)
	if code := e.up(t); code != 0 {
		t.Fatalf("exit %d, stderr: %s", code, e.errOut)
	}
	e.mark()
	want := []string{"kind.Create", "open", "state(Target k8s)", "docker image save failcraft-services:dev", "kind.LoadImage",
		"addon envoy-gateway", "addon metrics-server", installedRel, "forward pg-0:5432", "migrate host " + fakeForward + " user failcraft"}
	if !slices.Equal(e.events, want) {
		t.Fatalf("events\n%q\nwant\n%q", e.events, want)
	}
	if e.stops != 1 {
		t.Fatalf("the port-forward was stopped %d times", e.stops)
	}
	for _, s := range []string{"flashsale design 01-naive-rmw is up (cluster failcraft-flashsale, profile lean)", "entry  http://127.0.0.1:",
		"kubeconfig  " + e.kubeconfig() + "  (only this file; failcraft never uses ~/.kube)"} {
		if !strings.Contains(e.out.String(), s) {
			t.Errorf("out lacks %q:\n%s", s, e.out)
		}
	}
	st, err := stack.LoadState(e.home, "flashsale")
	if err != nil || st.Kube == nil || st.Kube.Cluster != testCluster || st.Kube.Namespace != testCluster || st.Kube.Profile != "lean" ||
		st.Kube.EntryPort == 0 || !slices.Equal(st.Kube.Addons, []string{"envoy-gateway", "metrics-server"}) {
		t.Fatalf("state %+v %+v, %v", st, st.Kube, err)
	}
	if !strings.Contains(e.out.String(), fmt.Sprintf("127.0.0.1:%d", st.Kube.EntryPort)) {
		t.Fatalf("entry port %d not printed:\n%s", st.Kube.EntryPort, e.out)
	}
	if strings.Contains(e.out.String(), st.Secrets.PGSuper) || strings.Contains(e.errOut.String(), st.Secrets.PGSuper) {
		t.Fatal("a password was printed")
	}
}

func TestUpK8sRefusesBadProjectName(t *testing.T) {
	for _, name := range []string{"dev", "failcraft_x"} { // ProjectName refuses the first, ValidateName the second
		t.Run(name, func(t *testing.T) {
			e := newKubeEnv(t)
			t.Setenv("FAILCRAFT_PROJECT", name)
			if code := e.up(t); code != 2 {
				t.Fatalf("exit %d, stderr: %s", code, e.errOut)
			}
			if len(e.kind.calls) != 0 {
				t.Fatalf("kind calls %v", e.kind.calls)
			}
		})
	}
}

func TestUpK8sNeedsConfirmation(t *testing.T) {
	e := newKubeEnv(t)
	if code := run([]string{"up", "flashsale", "--target", "k8s", "--no-ui"}, e.a); code != 2 {
		t.Fatalf("exit %d, stderr: %s", code, e.errOut)
	}
	if !strings.Contains(e.errOut.String(), "pass --yes to confirm non-interactively") || len(e.kind.calls) != 0 {
		t.Fatalf("kind calls %v, stderr: %s", e.kind.calls, e.errOut)
	}
}

func TestUpK8sAsksWhatItWillCreate(t *testing.T) {
	e := newKubeEnv(t)
	e.a.interactive = true
	e.a.in = strings.NewReader("n\n")
	if code := run([]string{"up", "flashsale", "--target", "k8s", "--profile", "full", "--no-ui"}, e.a); code == 0 {
		t.Fatal("a no was taken as a yes")
	}
	want := "Create kind cluster failcraft-flashsale (full, 3 node(s)) and start 5 workloads with add-ons envoy-gateway, metrics-server? [y/N] "
	if !strings.Contains(e.out.String(), want) || len(e.kind.calls) != 0 {
		t.Fatalf("kind calls %v, out:\n%s", e.kind.calls, e.out)
	}
}

func TestUpK8sPreflightRefusal(t *testing.T) {
	e := newKubeEnv(t)
	e.docker.info = `{"ServerVersion":"29.8.2","NCPU":16,"MemTotal":1073741824,"Architecture":"aarch64"}`
	if code := e.up(t); code != 2 {
		t.Fatalf("exit %d, stderr: %s", code, e.errOut)
	}
	if len(e.kind.calls) != 0 || !strings.Contains(e.out.String(), "kind nodes (lean)") {
		t.Fatalf("kind calls %v, out:\n%s", e.kind.calls, e.out)
	}
}

func TestUpK8sGuardRefusal(t *testing.T) {
	e := newKubeEnv(t)
	e.openErr = fmt.Errorf("x: %w", kube.ErrRefused)
	if code := e.up(t); code != 2 {
		t.Fatalf("exit %d, stderr: %s", code, e.errOut)
	}
	if e.helmCalls != 0 {
		t.Fatalf("helm was called %d times", e.helmCalls)
	}
}

func TestUpK8sRefusesPostgres(t *testing.T) {
	e := newKubeEnv(t)
	if code := e.up(t, "--postgres", ownDSN); code != 2 || !strings.Contains(e.errOut.String(), "--postgres works only with --target docker") {
		t.Fatalf("exit %d, stderr: %s", code, e.errOut)
	}
	if len(e.kind.calls) != 0 {
		t.Fatalf("kind calls %v", e.kind.calls)
	}
}

func TestUpK8sRefusesObservability(t *testing.T) {
	e := newKubeEnv(t)
	if code := e.up(t, "--observability"); code != 2 || !strings.Contains(e.errOut.String(), "--observability is not available with --target k8s yet") {
		t.Fatalf("exit %d, stderr: %s", code, e.errOut)
	}
	if len(e.kind.calls) != 0 {
		t.Fatalf("kind calls %v", e.kind.calls)
	}
}

func TestUpRefusesOtherTargetK8s(t *testing.T) {
	t.Run("docker then k8s", func(t *testing.T) {
		e := newKubeEnv(t)
		if err := stack.SaveState(e.home, stack.State{Sim: "flashsale", Project: testCluster}); err != nil {
			t.Fatal(err)
		}
		if code := e.up(t); code != 1 || !strings.Contains(e.errOut.String(), "a stack is already up (docker postgres): run failcraft down --purge first") {
			t.Fatalf("exit %d, stderr: %s", code, e.errOut)
		}
		if len(e.kind.calls) != 0 {
			t.Fatalf("kind calls %v", e.kind.calls)
		}
	})
	t.Run("k8s then docker", func(t *testing.T) {
		e := newKubeEnv(t)
		if err := stack.SaveState(e.home, stack.State{Sim: "flashsale", Project: testCluster, Target: "k8s"}); err != nil {
			t.Fatal(err)
		}
		if code := run([]string{"up", "flashsale", "--yes", "--no-ui"}, e.a); code != 1 ||
			!strings.Contains(e.errOut.String(), "a stack is already up (kind cluster failcraft-flashsale): run failcraft down --purge first") {
			t.Fatalf("exit %d, stderr: %s", code, e.errOut)
		}
		if n := len(e.docker.composeCalls()); n != 0 {
			t.Fatalf("compose calls %d", n)
		}
	})
}

func TestUpK8sReusesEntryPort(t *testing.T) {
	e := newKubeEnv(t)
	secrets, err := stack.NewSecrets()
	if err != nil {
		t.Fatal(err)
	}
	if err := stack.SaveState(e.home, stack.State{Sim: "flashsale", Project: testCluster, Target: "k8s", Secrets: secrets,
		Kube: &stack.KubeState{Cluster: testCluster, Namespace: testCluster, Profile: "lean", EntryPort: 41000}}); err != nil {
		t.Fatal(err)
	}
	if path, err := kube.KubeconfigPath(e.home, testCluster); err != nil || os.WriteFile(path, []byte("kubeconfig"), 0o600) != nil {
		t.Fatalf("kubeconfig: %v", err)
	}
	e.kind.clusters = []string{testCluster}
	if code := e.up(t); code != 0 {
		t.Fatalf("exit %d, stderr: %s", code, e.errOut)
	}
	if slices.Contains(e.kind.calls, "kind.Create") || !strings.Contains(e.out.String(), "127.0.0.1:41000") {
		t.Fatalf("kind calls %v, out:\n%s", e.kind.calls, e.out)
	}
}

func TestManifestsWritten(t *testing.T) {
	e := newKubeEnv(t)
	if code := e.up(t); code != 0 {
		t.Fatalf("exit %d, stderr: %s", code, e.errOut)
	}
	path := filepath.Join(stack.Dir(e.home, "flashsale"), "manifests.yaml")
	fi, err := os.Stat(path)
	if err != nil || fi.Mode().Perm() != 0o600 {
		t.Fatalf("manifests.yaml: %v %v", fi, err)
	}
	b, err := os.ReadFile(path) //nolint:gosec // the test's temp home
	if err != nil || !strings.Contains(string(b), "kind: Deployment") {
		t.Fatalf("manifests.yaml: %v\n%s", err, b)
	}
}

func TestDownK8sKeepsCluster(t *testing.T) {
	e := newKubeEnv(t)
	if code := e.up(t); code != 0 {
		t.Fatalf("up: exit %d, stderr: %s", code, e.errOut)
	}
	if code := run([]string{"down"}, e.a); code != 0 {
		t.Fatalf("down: exit %d, stderr: %s", code, e.errOut)
	}
	if _, ok, err := e.runner.Installed(testCluster, testCluster); ok || err != nil {
		t.Fatalf("release still installed (%v)", err)
	}
	if slices.ContainsFunc(e.kind.calls, func(c string) bool { return strings.HasPrefix(c, "kind.Delete") }) || len(e.docker.composeCalls()) != 0 {
		t.Fatalf("kind calls %v, compose calls %v", e.kind.calls, e.docker.composeCalls())
	}
	if _, err := stack.LoadState(e.home, "flashsale"); err != nil {
		t.Fatalf("state removed: %v", err)
	}
	if !strings.Contains(e.out.String(), "flashsale is down (cluster failcraft-flashsale kept; --purge deletes it)") {
		t.Fatalf("out:\n%s", e.out)
	}
}

func TestDownK8sPurgeDeletesOwnCluster(t *testing.T) {
	e := newKubeEnv(t)
	if code := e.up(t); code != 0 {
		t.Fatalf("up: exit %d, stderr: %s", code, e.errOut)
	}
	if err := stack.WriteCompose(e.home, "flashsale", []byte("{}")); err != nil {
		t.Fatal(err)
	}
	if code := run([]string{"down", "--purge"}, e.a); code != 2 || slices.ContainsFunc(e.kind.calls, func(c string) bool { return strings.HasPrefix(c, "kind.Delete") }) {
		t.Fatalf("without --yes: exit %d, kind calls %v", code, e.kind.calls)
	}
	if code := run([]string{"down", "--purge", "--yes"}, e.a); code != 0 {
		t.Fatalf("down: exit %d, stderr: %s", code, e.errOut)
	}
	if want := "kind.Delete " + testCluster + " " + e.kubeconfig(); !slices.Contains(e.kind.calls, want) {
		t.Fatalf("kind calls %v, want %q", e.kind.calls, want)
	}
	for _, name := range []string{"stack.json", "compose.json", "manifests.yaml"} {
		if _, err := os.Stat(filepath.Join(stack.Dir(e.home, "flashsale"), name)); !os.IsNotExist(err) {
			t.Errorf("%s survived --purge: %v", name, err)
		}
	}
	if _, err := os.Stat(e.kubeconfig()); !os.IsNotExist(err) {
		t.Errorf("kubeconfig survived --purge: %v", err)
	}
	if len(e.docker.composeCalls()) != 0 {
		t.Fatalf("compose calls %v", e.docker.composeCalls())
	}
}

func TestDownK8sWithoutState(t *testing.T) {
	e := newKubeEnv(t)
	e.kind.clusters = []string{testCluster}
	if code := run([]string{"down", "--purge", "--yes"}, e.a); code != 0 {
		t.Fatalf("exit %d, stderr: %s", code, e.errOut)
	}
	if want := "kind.Delete " + testCluster + " " + e.kubeconfig(); !slices.Contains(e.kind.calls, want) || len(e.docker.composeCalls()) != 0 {
		t.Fatalf("kind calls %v, compose calls %v", e.kind.calls, e.docker.composeCalls())
	}
}

func TestDoctorK8s(t *testing.T) {
	e := newKubeEnv(t)
	if code := run([]string{"doctor", "--target", "k8s"}, e.a); code != 0 {
		t.Fatalf("exit %d, stderr: %s", code, e.errOut)
	}
	for _, s := range []string{"kind nodes (lean)", "add-on metrics-server"} {
		if !strings.Contains(e.out.String(), s) {
			t.Errorf("out lacks %q:\n%s", s, e.out)
		}
	}
	if strings.Contains(e.out.String(), "storage class") || slices.Contains(e.events, "open") {
		t.Fatalf("no cluster, yet it was evaluated: events %v\n%s", e.events, e.out)
	}
	e.kind.clusters = []string{testCluster}
	e.out.Reset()
	if code := run([]string{"doctor", "--target", "k8s"}, e.a); code != 0 {
		t.Fatalf("exit %d, stderr: %s", code, e.errOut)
	}
	if !strings.Contains(e.out.String(), "storage class: standard") || slices.Contains(e.kind.calls, "kind.Create") {
		t.Fatalf("kind calls %v, out:\n%s", e.kind.calls, e.out)
	}
}

func TestUpK8sKeepsTheClusterProfile(t *testing.T) {
	e := newKubeEnv(t)
	if code := e.up(t); code != 0 {
		t.Fatalf("up: exit %d, stderr: %s", code, e.errOut)
	}
	if code := e.up(t, "--profile", "full"); code != 1 || !strings.Contains(e.errOut.String(), "was created with profile lean") {
		t.Fatalf("exit %d, stderr: %s", code, e.errOut)
	}
	if st, err := stack.LoadState(e.home, "flashsale"); err != nil || st.Kube.Profile != "lean" {
		t.Fatalf("state %+v, %v", st.Kube, err)
	}
}

func TestDownK8sWithCorruptState(t *testing.T) {
	e := newKubeEnv(t)
	e.kind.clusters = []string{testCluster}
	if err := stack.WriteCompose(e.home, "flashsale", []byte("{}")); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(stack.Dir(e.home, "flashsale"), "stack.json"), []byte("{oops"), 0o600); err != nil {
		t.Fatal(err)
	}
	if code := run([]string{"down", "--purge", "--yes"}, e.a); code != 0 {
		t.Fatalf("exit %d, stderr: %s", code, e.errOut)
	}
	if !slices.Contains(e.kind.calls, "kind.Delete "+testCluster+" "+e.kubeconfig()) || len(e.docker.composeCalls()) != 0 {
		t.Fatalf("kind calls %v, compose calls %v", e.kind.calls, e.docker.composeCalls())
	}
}

// saveKubeState records a design 01 stack on the k8s target, entry port 41000, with the default add-ons.
func (e *kubeEnv) saveKubeState(t *testing.T) stack.State {
	t.Helper()
	simFS, err := assets.Sim(flashsale.SimID)
	if err != nil {
		t.Fatal(err)
	}
	id, raw, err := flashsale.ResolveDesign(simFS, "1")
	if err != nil {
		t.Fatal(err)
	}
	secrets, err := stack.NewSecrets()
	if err != nil {
		t.Fatal(err)
	}
	st := stack.State{Sim: flashsale.SimID, DesignID: id, Project: testCluster, Design: raw, Secrets: secrets, Target: "k8s", CreatedAt: time.Now(),
		Kube: &stack.KubeState{Cluster: testCluster, Namespace: testCluster, Profile: "lean", EntryPort: 41000, Addons: addons.DefaultAddons}}
	if err := stack.SaveState(e.home, st); err != nil {
		t.Fatal(err)
	}
	return st
}

func readyPod(ns, name, app string) *corev1.Pod {
	return &corev1.Pod{ObjectMeta: metav1.ObjectMeta{Name: name, Namespace: ns, Labels: map[string]string{"app.kubernetes.io/name": app}},
		Status: corev1.PodStatus{Phase: corev1.PodRunning, Conditions: []corev1.PodCondition{{Type: corev1.PodReady, Status: corev1.ConditionTrue}}}}
}

// runningCluster is clusterObjects plus two ready checkout pods, a pending one, and the pay and toxiproxy services.
func runningCluster(ns string) []runtime.Object {
	pending := readyPod(ns, "checkout-z", "checkout")
	pending.Status.Conditions[0].Status = corev1.ConditionFalse
	return append(clusterObjects(ns), readyPod(ns, "checkout-y", "checkout"), readyPod(ns, "checkout-x", "checkout"), pending,
		&corev1.Service{ObjectMeta: metav1.ObjectMeta{Name: "pay", Namespace: ns}},
		&corev1.Service{ObjectMeta: metav1.ObjectMeta{Name: flashsale.ToxiproxyService, Namespace: ns}})
}

func TestKubeStackDepsEndpoints(t *testing.T) {
	e := newKubeEnv(t)
	e.objects = runningCluster
	st := e.saveKubeState(t)
	deps, closeDB, err := e.a.kubeStackDeps(t.Context(), st)
	if err != nil {
		t.Fatal(err)
	}
	_ = closeDB // closing would close the fake (nil) connection; the forward is checked through Reconnect below
	c := &kube.Cluster{Namespace: testCluster, APIBase: fakeAPIBase}
	ep := deps.Endpoints
	if ep.LB != "http://127.0.0.1:41000" || ep.Fakepay != c.ServiceProxyURL("pay", 8080) {
		t.Errorf("LB %q, Fakepay %q", ep.LB, ep.Fakepay)
	}
	wantCheckouts := []string{c.PodProxyURL("checkout-x", 8080), c.PodProxyURL("checkout-y", 8080)}
	if got, err := ep.ListCheckouts(t.Context()); err != nil || !slices.Equal(got, wantCheckouts) {
		t.Errorf("ListCheckouts %q %v, want %q", got, err, wantCheckouts)
	}
	if !slices.Equal(ep.Checkouts, wantCheckouts) {
		t.Errorf("Checkouts %q", ep.Checkouts)
	}
	if deps.HTTP == nil || deps.HTTP.Timeout != 10*time.Second {
		t.Errorf("HTTP %+v", deps.HTTP)
	}
	if deps.Faults == nil || deps.Faults.Toxi.Base != c.ServiceProxyURL(flashsale.ToxiproxyService, 8474) || deps.Faults.Project != testCluster {
		t.Fatalf("faults %+v", deps.Faults)
	}
	for role, tg := range deps.Faults.Targets { // no Docker on this target: workloads, and proxies for the links
		if len(tg.Services) != 0 || len(tg.Workloads) == 0 || (role != "checkout" && len(tg.Proxies) == 0) {
			t.Errorf("target %s: %+v", role, tg)
		}
	}
	env := deps.Env
	if env.Target != "k8s" || env.ComposeVersion != "" || env.DockerVersion != "29.8.2" || env.Kubernetes == nil {
		t.Fatalf("env %+v", env)
	}
	k := env.Kubernetes
	if k.Profile != "lean" || k.Nodes != 1 || k.KindVersion == "" || !strings.HasPrefix(k.NodeImage, "kindest/node:") ||
		len(k.Addons) != len(addons.DefaultAddons) || k.Addons["metrics-server"] == "" {
		t.Errorf("kubernetes %+v", k)
	}
	if want := []string{"state(Target k8s)", "open", "forward pg-0:5432", "connect " + fakeForward}; !slices.Equal(e.events, want) {
		t.Errorf("events %q, want %q", e.events, want)
	}
	if _, err := deps.Reconnect(t.Context()); err != nil || e.stops != 1 || e.events[len(e.events)-2] != "forward pg-0:5432" {
		t.Errorf("reconnect: %v, stops %d, events %q", err, e.stops, e.events)
	}
}

func TestRunDispatchesOnTarget(t *testing.T) {
	e := newKubeEnv(t)
	e.objects = runningCluster
	e.saveKubeState(t)
	_, st, _, err := e.a.deps(t.Context(), flashsale.SimID)
	if err != nil || st.Target != "k8s" {
		t.Fatalf("deps: %v (target %q)", err, st.Target)
	}
	for _, c := range e.docker.calls {
		if c[0] == "compose" && slices.Contains(c, "ps") {
			t.Fatalf("docker compose ps called on the k8s target: %q", c)
		}
	}
}

func TestStackViewK8s(t *testing.T) {
	e := newKubeEnv(t)
	three := int32(3)
	e.objects = func(ns string) []runtime.Object { // the checkout Deployment is 2/3 ready; no pg StatefulSet
		return []runtime.Object{&appsv1.Deployment{ObjectMeta: metav1.ObjectMeta{Name: "checkout", Namespace: ns},
			Spec: appsv1.DeploymentSpec{Replicas: &three}, Status: appsv1.DeploymentStatus{ReadyReplicas: 2}},
			&appsv1.Deployment{ObjectMeta: metav1.ObjectMeta{Name: "lb", Namespace: ns}, Status: appsv1.DeploymentStatus{ReadyReplicas: 1}}}
	}
	e.saveKubeState(t)
	v, err := e.a.stackView(t.Context(), flashsale.SimID)
	if err != nil || v == nil {
		t.Fatalf("%+v %v", v, err)
	}
	byName := map[string][2]string{}
	for _, s := range v.Services {
		byName[s.Name] = [2]string{s.State, s.Health}
	}
	if byName["checkout"] != [2]string{"running", "starting"} || byName["lb"] != [2]string{"running", "healthy"} || byName["pg"][0] != "missing" {
		t.Fatalf("states: %v", byName)
	}
	if len(e.docker.calls) != 0 {
		t.Fatalf("docker calls %q", e.docker.calls)
	}
}

func TestUpMeshNeedsFullProfile(t *testing.T) {
	e := newKubeEnv(t)
	if code := e.up(t, "--design", "17"); code != 2 {
		t.Fatalf("exit %d, stderr: %s, out: %s", code, e.errOut, e.out)
	}
	if len(e.kind.calls) != 0 || !strings.Contains(e.out.String(), "--profile full") {
		t.Fatalf("kind calls %v, out: %s", e.kind.calls, e.out)
	}
}

// A design with a Valkey stock, a queue and a worker gets forwards to the stores and API-proxy URLs for the
// worker, so the run can seed the stock and reset the worker as on Docker.
func TestKubeAsyncEndpoints(t *testing.T) {
	e := newKubeEnv(t)
	simFS, err := assets.Sim(flashsale.SimID)
	if err != nil {
		t.Fatal(err)
	}
	_, raw, err := flashsale.ResolveDesign(simFS, "8")
	if err != nil {
		t.Fatal(err)
	}
	d, err := flashsale.ParseDesign(raw)
	if err != nil {
		t.Fatal(err)
	}
	secrets, err := stack.NewSecrets()
	if err != nil {
		t.Fatal(err)
	}
	st := stack.State{Secrets: secrets, Kube: &stack.KubeState{Namespace: testCluster}}
	svcs, err := kubeServices(d, st)
	if err != nil {
		t.Fatal(err)
	}
	var objs []runtime.Object
	for _, s := range svcs {
		if s.Kind == "cache_kv" || s.Kind == "queue_stream" {
			objs = append(objs, readyPod(testCluster, s.Name+"-0", s.Name))
		}
	}
	c := &kube.Cluster{Namespace: testCluster, APIBase: fakeAPIBase, Client: fake.NewClientset(objs...)}
	eps, stop, err := e.a.kubeAsyncEndpoints(t.Context(), c, svcs, nil)
	if err != nil {
		t.Fatal(err)
	}
	stop()
	if e.stops == 0 {
		t.Error("forwards were not stopped")
	}
	var workers int
	for _, s := range svcs {
		switch s.Kind {
		case "cache_kv":
			if eps[s.Name][6379] == "" || eps[s.Name][6379] == fakeForward { // a relay's own local address, not the pod forward
				t.Errorf("%s endpoints %v", s.Name, eps[s.Name])
			}
		case "worker", "outbox_relay", "reservation_expiry", "reconciler":
			workers++
			if eps[s.Name][servicePort] != c.ServiceProxyURL(s.Name, servicePort) {
				t.Errorf("%s endpoints %v", s.Name, eps[s.Name])
			}
		}
	}
	if workers == 0 {
		t.Fatal("preset 8 has no worker service")
	}
	pods := []runtime.Object{readyPod(testCluster, "worker-b", "worker"), readyPod(testCluster, "worker-a", "worker")}
	c.Client = fake.NewClientset(pods...)
	got, err := kubeJobPods(t.Context(), c, []realrun.JobEndpoint{{Name: "worker", URL: "x"}})
	if err != nil || len(got) != 2 || got[0].Name != "worker-a" || got[1].URL != c.PodProxyURL("worker-b", servicePort) {
		t.Fatalf("job pods %+v err %v", got, err)
	}
	proxies := &faults.Toxiproxy{Base: c.ServiceProxyURL(flashsale.ToxiproxyService, flashsale.ToxiproxyAPIPort)}
	async, jobs, err := asyncRunDeps(d, svcs, eps, secrets, &faults.Executor{Kube: c, Toxi: proxies})
	if err != nil || async == nil || async.Valkey == nil || len(jobs) != workers || !strings.HasPrefix(jobs[0].URL, fakeAPIBase+"/api/") {
		t.Fatalf("async %+v jobs %+v err %v", async, jobs, err)
	}
}

// list reads a k8s stack's state from its pods: Compose has no containers for it.
func TestListReportsAKubeStackFromItsPods(t *testing.T) {
	e := newKubeEnv(t)
	if err := stack.SaveState(e.home, stack.State{Sim: "flashsale", DesignID: "11-k8s-hpa-spike", Project: "failcraft-flashsale", Target: "k8s",
		Kube: &stack.KubeState{Cluster: "failcraft-flashsale", Namespace: "failcraft-flashsale", Profile: "lean"}}); err != nil {
		t.Fatal(err)
	}
	if code := run([]string{"list"}, e.a); code != 0 {
		t.Fatalf("exit %d, stderr %s", code, e.errOut)
	}
	if out := e.out.String(); !strings.Contains(out, "design 11-k8s-hpa-spike on kind cluster failcraft-flashsale") || strings.Contains(out, "data kept; run `failcraft up flashsale` to start it") {
		t.Fatalf("stack line:\n%s", out)
	}
}
