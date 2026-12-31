package main

import (
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/chinmay29hub/failcraft/cli/internal/assets"
	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

// Bad flags are refused with exit 2 before any container starts.
func TestUpRefusesBadFlagsBeforeDocker(t *testing.T) {
	for _, tc := range []struct {
		args []string
		want string
	}{
		{[]string{"--postgres", ""}, "--postgres needs a connection string"},
		{[]string{"--mysql", "", "--target", "k8s"}, "--mysql needs a connection string"},
		{[]string{"--opt-in", "bogus"}, `unknown --opt-in "bogus"`},
		{[]string{"--dev-ui", "http://127.0.0.1:99999"}, "the port must be 1..65535"},
		{[]string{"--dev-ui", "http://example.com:3000"}, "use an http URL on 127.0.0.1"},
	} {
		e := newLifeEnv(t)
		code := run(append([]string{"up", "flashsale", "--yes"}, tc.args...), e.a)
		if code != 2 || !strings.Contains(e.errOut.String(), tc.want) {
			t.Errorf("%v: exit %d, stderr %q, want %q", tc.args, code, e.errOut, tc.want)
		}
		for _, c := range e.docker.calls {
			if strings.Contains(strings.Join(c, " "), "compose") && strings.Contains(strings.Join(c, " "), " up") {
				t.Errorf("%v: started containers: %v", tc.args, c)
			}
		}
	}
}

// Switching designs over a stack that still has containers is refused, also between two design files.
func TestUpRefusesADesignSwitchOverAStackThatIsUp(t *testing.T) {
	simFS, err := assets.Sim(flashsale.SimID)
	if err != nil {
		t.Fatal(err)
	}
	_, raw1, err := flashsale.ResolveDesign(simFS, "1")
	if err != nil {
		t.Fatal(err)
	}
	_, raw2, err := flashsale.ResolveDesign(simFS, "2")
	if err != nil {
		t.Fatal(err)
	}
	file := filepath.Join(t.TempDir(), "mine.json")
	if err := os.WriteFile(file, raw2, 0o600); err != nil {
		t.Fatal(err)
	}
	for _, tc := range []struct {
		prevID string
		design string
	}{
		{"01-naive-rmw", "2"},
		{"custom", file}, // both are "custom": only the content differs
	} {
		e := newLifeEnv(t)
		if err := stack.SaveState(e.home, stack.State{Sim: flashsale.SimID, Project: "failcraft-flashsale", Target: "docker", DesignID: tc.prevID, Design: raw1}); err != nil {
			t.Fatal(err)
		}
		code := run([]string{"up", "flashsale", "--yes", "--design", tc.design}, e.a)
		if code != 1 || !strings.Contains(e.errOut.String(), "is still up: run failcraft down first") || !strings.Contains(e.errOut.String(), "--design "+tc.design) {
			t.Errorf("%s -> %s: exit %d, stderr %q", tc.prevID, tc.design, code, e.errOut)
		}
	}
}

// A saved design whose containers are gone does not block a switch: up goes on to Compose.
func TestUpSwitchesDesignOverAStoppedStack(t *testing.T) {
	simFS, err := assets.Sim(flashsale.SimID)
	if err != nil {
		t.Fatal(err)
	}
	_, raw1, err := flashsale.ResolveDesign(simFS, "1")
	if err != nil {
		t.Fatal(err)
	}
	e := newLifeEnv(t)
	e.docker.ps = "" // compose ps lists no container
	if err := stack.SaveState(e.home, stack.State{Sim: flashsale.SimID, Project: "failcraft-flashsale", Target: "docker", DesignID: "01-naive-rmw", Design: raw1}); err != nil {
		t.Fatal(err)
	}
	_ = run([]string{"up", "flashsale", "--yes", "--no-ui", "--design", "2"}, e.a)
	if strings.Contains(e.errOut.String(), "is still up") || len(e.docker.composeCalls()) == 0 {
		t.Fatalf("the switch was refused or Compose never ran: stderr %q", e.errOut)
	}
}

// Every bad flag value exits 2, as GUIDE.md promises.
func TestBadFlagValuesExitTwo(t *testing.T) {
	for _, args := range [][]string{
		{"run", "nosuchsim"}, // run's flag values: TestRunRefusesBadScenarioAndFlags
		{"up", "flashsale", "--yes", "--target", "nomad"},
		{"doctor", "--target", "nomad"},
	} {
		e := newLifeEnv(t)
		if code := run(args, e.a); code != 2 {
			t.Errorf("%v: exit %d, stderr %q", args, code, e.errOut)
		}
	}
}

func TestUpRefusesOptInOnTheK8sTarget(t *testing.T) {
	e := newLifeEnv(t)
	if code := run([]string{"up", "flashsale", "--yes", "--target", "k8s", "--opt-in", "envoy"}, e.a); code != 2 || !strings.Contains(e.errOut.String(), "--opt-in works only with --target docker") {
		t.Fatalf("exit %d, stderr %q", code, e.errOut)
	}
}

// /dev/null is a character device but not a terminal: `failcraft up < /dev/null` must not wait for an answer.
func TestIsTerminalRefusesDevNull(t *testing.T) {
	f, err := os.Open(os.DevNull)
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = f.Close() }()
	if isTerminal(f) {
		t.Fatalf("%s was taken for a terminal", os.DevNull)
	}
}

// doctor runs the engine's design check, so a design `up` would refuse fails doctor too, before Docker.
func TestDoctorRunsTheEngineDesignCheck(t *testing.T) {
	simFS, err := assets.Sim(flashsale.SimID)
	if err != nil {
		t.Fatal(err)
	}
	_, raw, err := flashsale.ResolveDesign(simFS, "1")
	if err != nil {
		t.Fatal(err)
	}
	bad := strings.Replace(string(raw), `"pool_size": 10,`, "", 1)
	if bad == string(raw) {
		t.Fatal("preset 1 has no pool_size to remove")
	}
	file := filepath.Join(t.TempDir(), "bad.json")
	if err := os.WriteFile(file, []byte(bad), 0o600); err != nil {
		t.Fatal(err)
	}
	e := newLifeEnv(t)
	if code := run([]string{"doctor", "--design", file}, e.a); code != 1 || !strings.Contains(e.errOut.String(), "pool_size") {
		t.Fatalf("exit %d, stderr %q", code, e.errOut)
	}
	if len(e.docker.calls) != 0 {
		t.Errorf("docker was called: %v", e.docker.calls)
	}
}

// An HPA's min_replicas above the deployment's replicas scales it up at once: the cluster checks
// must count those pods, or `up` waits for pods that never fit.
func TestClusterNeedsCountTheAutoscalerMinimum(t *testing.T) {
	svcs := []stack.Service{
		{Name: "checkout", Replicas: 6, MemEstimateMiB: 64, Kube: &stack.KubeWorkload{
			Requests:  stack.Resources{CPUMilli: 1000, MemMiB: 256},
			Autoscale: &stack.Autoscale{Kind: "hpa", Min: 60, Max: 80},
		}},
		{Name: "pg", CPUs: 8, MemEstimateMiB: 144, CNPG: &stack.CNPG{Instances: 3}},      // three instance pods
		{Name: "pay", Kube: &stack.KubeWorkload{Limits: stack.Resources{CPUMilli: 500}}}, // a limit alone is requested
	}
	if want := 60*1000 + 3*1000 + 500; needCPUMilli(svcs) != want {
		t.Errorf("needCPUMilli = %d, want %d", needCPUMilli(svcs), want)
	}
	if want := 60*256 + 3*144; needMiB(svcs) != want {
		t.Errorf("needMiB = %d, want %d", needMiB(svcs), want)
	}
	simFS, err := assets.Sim(flashsale.SimID)
	if err != nil {
		t.Fatal(err)
	}
	for preset, want := range map[string][2]int{"1": {0, 0}, "13": {100, 128}, "17": {210, 672}} {
		_, raw, err := flashsale.ResolveDesign(simFS, preset)
		if err != nil {
			t.Fatal(err)
		}
		d, err := flashsale.ParseDesign(raw)
		if err != nil {
			t.Fatal(err)
		}
		if cpu, mib := laterPodNeeds(d); [2]int{cpu, mib} != want {
			t.Errorf("design %s: later pods need %dm, %d MiB, want %v", preset, cpu, mib, want)
		}
	}
}
