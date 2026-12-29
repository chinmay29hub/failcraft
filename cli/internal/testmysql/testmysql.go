// Package testmysql starts a throwaway MySQL for integration tests.
package testmysql

import (
	"context"
	"encoding/json"
	"os"
	"os/exec"
	"strings"
	"testing"

	"github.com/testcontainers/testcontainers-go"
	tclog "github.com/testcontainers/testcontainers-go/log"
	tcmysql "github.com/testcontainers/testcontainers-go/modules/mysql"
)

// Password is root's password in the container.
const Password = "root"

// Start runs the pinned mysql image (database failcraft_flashsale) and returns its host:port. The container
// stops when the test ends. imagesJSON is the path of images.json relative to the test's package directory.
func Start(t *testing.T, imagesJSON string) string {
	t.Helper()
	ctx := context.Background()
	useDockerContext(ctx)
	ctr, err := tcmysql.Run(ctx, ref(t, imagesJSON), testcontainers.WithLogger(tclog.TestLogger(t)),
		tcmysql.WithDatabase("failcraft_flashsale"), tcmysql.WithUsername("root"), tcmysql.WithPassword(Password))
	testcontainers.CleanupContainer(t, ctr)
	if err != nil {
		t.Fatal(err)
	}
	host, err := ctr.Host(ctx)
	if err != nil {
		t.Fatal(err)
	}
	port, err := ctr.MappedPort(ctx, "3306/tcp")
	if err != nil {
		t.Fatal(err)
	}
	return host + ":" + port.Port()
}

// useDockerContext points testcontainers at the current docker context's endpoint (OrbStack, Colima).
func useDockerContext(ctx context.Context) {
	if os.Getenv("DOCKER_HOST") != "" {
		return
	}
	out, err := exec.CommandContext(ctx, "docker", "context", "inspect", "--format", "{{.Endpoints.docker.Host}}").Output()
	if host := strings.TrimSpace(string(out)); err == nil && host != "" {
		_ = os.Setenv("DOCKER_HOST", host)
	}
}

func ref(t *testing.T, imagesJSON string) string {
	t.Helper()
	raw, err := os.ReadFile(imagesJSON) //nolint:gosec // test helper: the path comes from the harness, not from input
	if err != nil {
		t.Fatal(err)
	}
	var table map[string]struct{ Ref string }
	if err := json.Unmarshal(raw, &table); err != nil || table["mysql"].Ref == "" {
		t.Fatalf("%s: no mysql ref (%v)", imagesJSON, err)
	}
	return table["mysql"].Ref
}
