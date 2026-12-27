package main

import (
	"strings"
	"testing"

	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

func TestCalibrateNeedsAStack(t *testing.T) {
	t.Setenv("FAILCRAFT_HOME", t.TempDir())
	a, _, errOut := testApp()
	if code := run([]string{"calibrate"}, a); code != 1 ||
		!strings.Contains(errOut.String(), "no stack is up: run `failcraft up flashsale` first") {
		t.Fatalf("exit %d, stderr %q", code, errOut.String())
	}
}

func TestCalibrateRejectsOtherSims(t *testing.T) {
	a, _, errOut := testApp()
	if code := run([]string{"calibrate", "toy"}, a); code != 1 ||
		!strings.Contains(errOut.String(), `unknown sim "toy"`) {
		t.Fatalf("exit %d, stderr %q", code, errOut.String())
	}
}

func TestCalibrateRefusesKubernetesBeforeDocker(t *testing.T) {
	home := t.TempDir()
	t.Setenv("FAILCRAFT_HOME", home)
	if err := stack.SaveState(home, stack.State{Sim: "flashsale", Project: "failcraft-test", Target: "k8s"}); err != nil {
		t.Fatal(err)
	}
	a, _, errOut := testApp()
	if code := run([]string{"calibrate", "flashsale"}, a); code != 1 ||
		!strings.Contains(errOut.String(), "calibration measures a Docker or own-Postgres stack") {
		t.Fatalf("exit %d, stderr %q", code, errOut.String())
	}
}

func TestCalibratePreservesUnsafeStackExitCode(t *testing.T) {
	home := t.TempDir()
	t.Setenv("FAILCRAFT_HOME", home)
	if err := stack.SaveState(home, stack.State{Sim: "flashsale", Project: "unowned"}); err != nil {
		t.Fatal(err)
	}
	a, _, errOut := testApp()
	if code := run([]string{"calibrate"}, a); code != 2 || !strings.Contains(errOut.String(), "stack.json:") {
		t.Fatalf("exit %d, stderr %q", code, errOut.String())
	}
}
