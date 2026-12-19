// Package testpg starts a throwaway Postgres for integration tests.
package testpg

import (
	"context"
	"encoding/json"
	"fmt"
	"net/url"
	"os"
	"os/exec"
	"path/filepath"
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
	migrations = "../../../cli/internal/flashsale/migrations/*.sql"
)

// Start runs the pinned postgres image with maxConnections slots for non-superusers, creates the
// role failcraft_app (password "test") and applies the CLI's migrations. The container stops when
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
	conn, err := pgx.Connect(ctx, superDSN)
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = conn.Close(ctx) }()
	if _, err := conn.Exec(ctx, "CREATE ROLE failcraft_app LOGIN PASSWORD 'test'"); err != nil {
		t.Fatal(err)
	}
	if err := applyMigrations(ctx, conn); err != nil {
		t.Fatal(err)
	}
	u, err := url.Parse(superDSN)
	if err != nil {
		t.Fatal(err)
	}
	u.User = url.UserPassword("failcraft_app", "test")
	return superDSN, u.String()
}

func applyMigrations(ctx context.Context, conn *pgx.Conn) error {
	paths, err := filepath.Glob(migrations)
	if err != nil {
		return err
	}
	if len(paths) == 0 {
		return fmt.Errorf("no migrations match %s", migrations)
	}
	return pgx.BeginFunc(ctx, conn, func(tx pgx.Tx) error {
		for _, path := range paths {
			ddl, err := os.ReadFile(path) //nolint:gosec // paths come from the fixed migration glob
			if err != nil {
				return err
			}
			if _, err := tx.Exec(ctx, string(ddl)); err != nil {
				return fmt.Errorf("apply %s: %w", path, err)
			}
		}
		return nil
	})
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
