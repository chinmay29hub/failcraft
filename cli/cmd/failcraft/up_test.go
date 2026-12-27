package main

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"slices"
	"strings"
	"testing"

	"github.com/chinmay29hub/failcraft/cli/internal/docker"
	"github.com/chinmay29hub/failcraft/cli/internal/images"
	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

func TestUpK8sRefusesEmulateAMD64(t *testing.T) {
	e := newKubeEnv(t)
	if code := e.up(t, "--emulate-amd64"); code != 2 || !strings.Contains(e.errOut.String(), "--emulate-amd64 works only with --target docker") {
		t.Fatalf("exit %d, stderr: %s", code, e.errOut)
	}
	if len(e.kind.calls) != 0 {
		t.Fatalf("kind calls %v", e.kind.calls)
	}
}

func TestUpFlagsOptInAndEmulateAMD64(t *testing.T) {
	a, _, _ := testApp()
	cmd := newUpCmd(a)
	if err := cmd.ParseFlags([]string{"--opt-in", "cockroachdb,vitess", "--emulate-amd64"}); err != nil {
		t.Fatalf("parse flags: %v", err)
	}
	optIn, err := cmd.Flags().GetStringSlice("opt-in")
	if err != nil {
		t.Fatal(err)
	}
	if !slices.Equal(optIn, []string{"cockroachdb", "vitess"}) {
		t.Fatalf("opt-in = %v, want [cockroachdb vitess]", optIn)
	}
	emulate, err := cmd.Flags().GetBool("emulate-amd64")
	if err != nil {
		t.Fatal(err)
	}
	if !emulate {
		t.Fatal("emulate-amd64 = false, want true")
	}
}

func TestUpRunPreflightOptInAndEmulateAMD64(t *testing.T) {
	imgs := images.Table{
		"pg":     {Tag: "pg:18", Ref: "pg:18@sha256:aa", Sizes: map[string]int64{"linux/arm64": 100 << 20, "linux/amd64": 110 << 20}},
		"vitess": {Tag: "vitess:1", Ref: "vitess:1@sha256:ee", OptIn: "amd64 only; needs more than 4 GB", Sizes: map[string]int64{"linux/amd64": 80 << 20}},
	}
	newApp := func() (*app, *strings.Builder) {
		var out strings.Builder
		a := &app{
			out:    &out,
			errOut: io.Discard,
			docker: docker.Client{Exec: func(_ context.Context, _ io.Writer, args ...string) ([]byte, error) {
				switch args[0] {
				case "info":
					return []byte(healthyInfo), nil
				case "compose":
					return []byte("v5.5.0\n"), nil
				case "image":
					return nil, errors.New("Error: No such image")
				}
				return nil, nil
			}},
		}
		return a, &out
	}

	makeSvcs := func() []stack.Service {
		return []stack.Service{
			{Name: "pg", Box: "pg", Kind: "postgres", Image: "pg:18@sha256:aa", MemEstimateMiB: 256},
			{Name: "vt", Box: "vt", Kind: "distributed_sql", Image: "vitess:1@sha256:ee", MemEstimateMiB: 256},
		}
	}

	// Missing both --opt-in and --emulate-amd64 refuses (exit 2).
	a, out := newApp()
	err := a.runPreflight(context.Background(), "failcraft-flashsale", makeSvcs(), imgs, nil, false)
	if exitCode(err) != 2 {
		t.Fatalf("got exit %d (%v), out:\n%s", exitCode(err), err, out.String())
	}
	if !strings.Contains(out.String(), "re-run with --opt-in vitess") || !strings.Contains(out.String(), "re-run with --emulate-amd64") {
		t.Fatalf("missing hints:\n%s", out.String())
	}

	// With --opt-in vitess and --emulate-amd64: succeeds, warns, and sets Platform for Compose.
	a, out = newApp()
	svcs := makeSvcs()
	if err := a.runPreflight(context.Background(), "failcraft-flashsale", svcs, imgs, []string{"vitess"}, true); err != nil {
		t.Fatalf("unexpected error: %v\n%s", err, out.String())
	}
	if !strings.Contains(out.String(), "vitess runs under x86 emulation: slow, and timings will not match native") {
		t.Fatalf("missing emulation warning:\n%s", out.String())
	}
	b, err := stack.RenderCompose("failcraft-flashsale", svcs)
	if err != nil {
		t.Fatal(err)
	}
	var doc struct {
		Services map[string]struct {
			Platform string `json:"platform"`
		} `json:"services"`
	}
	if err := json.Unmarshal(b, &doc); err != nil {
		t.Fatal(err)
	}
	if doc.Services["vt"].Platform != "linux/amd64" {
		t.Errorf("vt platform = %q, want linux/amd64", doc.Services["vt"].Platform)
	}
	if doc.Services["pg"].Platform != "" {
		t.Errorf("pg platform = %q, want empty", doc.Services["pg"].Platform)
	}
}
