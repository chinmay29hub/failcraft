package main

import (
	"context"
	"io"
	"strings"
	"testing"

	"github.com/chinmay29hub/failcraft/cli/internal/docker"
)

func TestDoctorRefusalExits2(t *testing.T) {
	a, out, _ := testApp()
	a.docker = docker.Client{Exec: func(context.Context, io.Writer, ...string) ([]byte, error) {
		return nil, docker.ErrNoDocker
	}}
	if code := run([]string{"doctor"}, a); code != 2 {
		t.Fatalf("exit %d, output:\n%s", code, out)
	}
	if !strings.Contains(out.String(), "install Docker") {
		t.Fatalf("output lacks the install hint:\n%s", out)
	}
}

func TestDoctorPassesOnAHealthyMachine(t *testing.T) {
	a, out, _ := testApp()
	a.docker = docker.Client{Exec: func(_ context.Context, _ io.Writer, args ...string) ([]byte, error) {
		switch args[0] {
		case "info":
			return []byte(`{"ServerVersion":"29.8.2","NCPU":16,"MemTotal":34359738368,"Architecture":"aarch64"}`), nil
		case "compose":
			return []byte("v5.5.0\n"), nil
		case "image":
			return []byte("sha256:abc\n"), nil
		}
		return nil, nil // docker stats: nothing running
	}}
	if code := run([]string{"doctor", "--design", "3"}, a); code != 0 {
		t.Fatalf("exit %d, output:\n%s", code, out)
	}
	if strings.Contains(out.String(), "✗") {
		t.Fatalf("unexpected refusal:\n%s", out)
	}
}

func TestDoctorRejectsProfileOnDocker(t *testing.T) {
	a, _, errOut := testApp()
	if code := run([]string{"doctor", "--profile", "full"}, a); code != 1 ||
		!strings.Contains(errOut.String(), "only applies to --target k8s") {
		t.Fatalf("exit %d, stderr %q", code, errOut)
	}
}

func TestDoctorRejectsUnknownSimAndDesign(t *testing.T) {
	for _, args := range [][]string{{"doctor", "nope"}, {"doctor", "--design", "99"}} {
		a, _, errOut := testApp()
		if code := run(args, a); code != 1 || errOut.Len() == 0 {
			t.Errorf("%v: exit %d, stderr %q", args, code, errOut)
		}
	}
}
