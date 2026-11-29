// Package testpg starts a throwaway Postgres for integration tests.
package testpg

import (
	"context"
	"encoding/json"
	"fmt"
	"net/url"
	"os"
	"os/exec"
	"strings"
	"testing"

	"github.com/jackc/pgx/v5"
	"github.com/testcontainers/testcontainers-go"
	tclog "github.com/testcontainers/testcontainers-go/log"
	"github.com/testcontainers/testcontainers-go/modules/postgres"
)

// Paths are relative to the test's package directory, services/internal/<pkg>.
const (
	imagesJSON = "../../../cli/internal/images/images.json"
	migration  = "../../../cli/internal/flashsale/migrations/001_init.sql"
)

// Start runs the pinned postgres image with maxConnections slots for non-superusers, creates the
// role failcraft_app (password "test") and applies the CLI's migration. The container stops when
// the test ends.
func Start(t *testing.T, maxConnections int) (superDSN, appDSN string) {
	t.Helper()
	ctx := context.Background()
	useDockerContext(ctx)
	ctr, err := postgres.Run(ctx, postgresRef(t),
		testcontainers.WithLogger(tclog.TestLogger(t)),
		testcontainers.WithCmdArgs("-c", fmt.Sprintf("max_connections=%d", maxConnections+3),
			"-c", "superuser_reserved_connections=3"),
		postgres.BasicWaitStrategies(),
	)
	testcontainers.CleanupContainer(t, ctr)
	if err != nil {
		t.Fatal(err)
	}
	if superDSN, err = ctr.ConnectionString(ctx, "sslmode=disable"); err != nil {
		t.Fatal(err)
	}
	ddl, err := os.ReadFile(migration)
	if err != nil {
		t.Fatal(err)
	}
	conn, err := pgx.Connect(ctx, superDSN)
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = conn.Close(ctx) }()
	if _, err := conn.Exec(ctx, "CREATE ROLE failcraft_app LOGIN PASSWORD 'test'"); err != nil {
		t.Fatal(err)
	}
	if _, err := conn.Exec(ctx, string(ddl)); err != nil { // no arguments: simple protocol, many statements
		t.Fatalf("apply %s: %v", migration, err)
	}
	u, err := url.Parse(superDSN)
	if err != nil {
		t.Fatal(err)
	}
	u.User = url.UserPassword("failcraft_app", "test")
	return superDSN, u.String()
}

// useDockerContext points testcontainers, which ignores docker CLI contexts, at the current
// context's endpoint (OrbStack and Colima have no /var/run/docker.sock). A set DOCKER_HOST wins.
func useDockerContext(ctx context.Context) {
	if os.Getenv("DOCKER_HOST") != "" {
		return
	}
	out, err := exec.CommandContext(ctx, "docker", "context", "inspect", "--format", "{{.Endpoints.docker.Host}}").Output()
	if host := strings.TrimSpace(string(out)); err == nil && host != "" {
		_ = os.Setenv("DOCKER_HOST", host) // cannot fail for a valid key
	}
}

func postgresRef(t *testing.T) string {
	t.Helper()
	raw, err := os.ReadFile(imagesJSON)
	if err != nil {
		t.Fatal(err)
	}
	var table map[string]struct {
		Ref string `json:"ref"`
	}
	if err := json.Unmarshal(raw, &table); err != nil {
		t.Fatalf("%s: %v", imagesJSON, err)
	}
	ref := table["postgres"].Ref
	if ref == "" {
		t.Fatalf("%s: no postgres ref", imagesJSON)
	}
	return ref
}
