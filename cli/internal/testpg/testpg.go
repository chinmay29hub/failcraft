// Package testpg runs a throwaway Postgres in Docker for the CLI's integration tests.
package testpg

import (
	"bytes"
	"context"
	"crypto/rand"
	"encoding/hex"
	"net"
	"net/url"
	"runtime"
	"strings"
	"testing"
	"time"

	"github.com/jackc/pgx/v5"

	"github.com/chinmay29hub/failcraft/cli/internal/docker"
	"github.com/chinmay29hub/failcraft/cli/internal/images"
)

const readyWindow = 90 * time.Second

// Start runs the pinned postgres image (images.json) with a random superuser password and returns the
// superuser's DSN once the server accepts connections. Port 5432 is published on 127.0.0.1, or on Linux on
// the docker bridge gateway so that containers can reach it too (D1). The container is removed when the test
// ends. The test is skipped when Docker is unavailable.
func Start(t *testing.T) (superDSN string) {
	t.Helper()
	ctx := t.Context()
	if _, err := docker.SystemExec(ctx, nil, "info", "--format", "{{.ServerVersion}}"); err != nil {
		t.Skipf("docker is not available: %v", err)
	}
	table, err := images.Load()
	if err != nil {
		t.Fatal(err)
	}
	ref, _, err := table.Resolve("postgres")
	if err != nil {
		t.Fatal(err)
	}
	host := "127.0.0.1"
	if runtime.GOOS == "linux" {
		out, err := docker.SystemExec(ctx, nil, "network", "inspect", "bridge", "--format", "{{(index .IPAM.Config 0).Gateway}}")
		if err != nil {
			t.Fatal(err)
		}
		host = strings.TrimSpace(string(out))
	}
	b := make([]byte, 16)
	_, _ = rand.Read(b) // never fails
	password := hex.EncodeToString(b)

	out, err := docker.SystemExec(ctx, nil, "run", "-d", "--label", "failcraft.test=testpg",
		"-e", "POSTGRES_PASSWORD="+password, "-p", net.JoinHostPort(host, "")+":5432", ref)
	if err != nil {
		t.Fatal(err)
	}
	id := strings.TrimSpace(string(out))
	t.Cleanup(func() { // t.Context is already cancelled here
		if _, err := docker.SystemExec(context.Background(), nil, "rm", "-f", "-v", id); err != nil {
			t.Errorf("remove postgres container: %v", err)
		}
	})
	out, err = docker.SystemExec(ctx, nil, "port", id, "5432/tcp")
	if err != nil {
		t.Fatal(err)
	}
	hostport, _, _ := strings.Cut(strings.TrimSpace(string(out)), "\n")
	u := url.URL{Scheme: "postgres", User: url.UserPassword("postgres", password), Host: hostport,
		Path: "/postgres", RawQuery: "sslmode=disable"}
	superDSN = u.String()

	// The image's init server listens on the unix socket only, so a TCP connection means the final server.
	wctx, cancel := context.WithTimeout(ctx, readyWindow)
	defer cancel()
	for {
		conn, err := pgx.Connect(wctx, superDSN)
		if err == nil {
			_ = conn.Close(wctx)
			return superDSN
		}
		select {
		case <-wctx.Done():
			var logs bytes.Buffer // the server logs to stderr
			_, _ = docker.SystemExec(context.Background(), &logs, "logs", "--tail", "30", id)
			t.Fatalf("postgres did not become ready in %s: %v\n%s", readyWindow, err, logs.String())
		case <-time.After(250 * time.Millisecond):
		}
	}
}
