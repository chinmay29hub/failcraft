//go:build integration

package main

import (
	"bytes"
	"context"
	"errors"
	"os/exec"
	"strings"
	"testing"
	"time"

	"github.com/jackc/pgx/v5"

	"github.com/chinmay29hub/failcraft/cli/internal/docker"
	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

// realApp is a non-interactive app over real Docker.
func realApp() (*app, *bytes.Buffer, *bytes.Buffer) {
	out, errOut := &bytes.Buffer{}, &bytes.Buffer{}
	return &app{in: strings.NewReader(""), out: out, errOut: errOut,
		docker: docker.Client{Exec: docker.SystemExec}, migrate: flashsale.Migrate}, out, errOut
}

func TestUpDownLifecycle(t *testing.T) {
	if _, err := docker.SystemExec(t.Context(), nil, "info", "--format", "{{.ServerVersion}}"); err != nil {
		t.Skipf("docker is not available: %v", err)
	}
	home := t.TempDir()
	t.Setenv("FAILCRAFT_HOME", home)
	t.Setenv("FAILCRAFT_PROJECT", "failcraft-it")
	const project = "failcraft-it"
	t.Cleanup(func() { // never leave containers or volumes behind, whatever failed
		a, _, _ := realApp()
		_ = a.docker.ComposeDown(context.Background(), project, true)
	})

	a, out, errOut := realApp()
	if code := run([]string{"up", "flashsale", "--design", "1", "--yes", "--no-ui"}, a); code != 0 {
		t.Fatalf("up: exit %d\nstdout:\n%s\nstderr:\n%s", code, out, errOut)
	}

	ctx, cancel := context.WithTimeout(t.Context(), 30*time.Second)
	defer cancel()
	cs, err := a.docker.ComposePs(ctx, project)
	if err != nil {
		t.Fatal(err)
	}
	if len(cs) == 0 {
		t.Fatal("no containers")
	}
	for _, c := range cs {
		if c.State != "running" || (c.Health != "" && c.Health != "healthy") {
			t.Errorf("%s: state %q health %q", c.Service, c.State, c.Health)
		}
	}

	st, err := stack.LoadState(home, "flashsale")
	if err != nil {
		t.Fatal(err)
	}
	hostport := stack.Endpoints(cs)["pg"][postgresPort]
	if hostport == "" {
		t.Fatalf("postgres is not published: %v", stack.Endpoints(cs))
	}
	conn, err := pgx.Connect(ctx, "postgres://failcraft_app:"+st.Secrets.PGApp+"@"+hostport+"/failcraft?sslmode=disable")
	if err != nil {
		t.Fatalf("failcraft_app cannot connect: %v", err)
	}
	defer func() { _ = conn.Close(context.WithoutCancel(ctx)) }()
	var n int
	if err := conn.QueryRow(ctx, "SELECT count(*) FROM skus").Scan(&n); err != nil {
		t.Fatalf("SELECT from skus: %v", err)
	}

	out.Reset()
	errOut.Reset()
	if code := run([]string{"up", "flashsale", "--design", "1", "--yes", "--no-ui"}, a); code != 0 {
		t.Fatalf("second up: exit %d\nstderr:\n%s", code, errOut)
	}

	if code := run([]string{"down", "--purge", "--yes"}, a); code != 0 {
		t.Fatalf("down: exit %d\nstderr:\n%s", code, errOut)
	}
	vols, err := exec.CommandContext(ctx, "docker", "volume", "ls", "-q", "--filter", "label=com.docker.compose.project="+project).Output()
	if err != nil {
		t.Fatal(err)
	}
	if strings.TrimSpace(string(vols)) != "" {
		t.Errorf("volumes left behind:\n%s", vols)
	}
	if _, err := stack.LoadState(home, "flashsale"); !errors.Is(err, stack.ErrNoStack) {
		t.Errorf("state file survived: %v", err)
	}
}
