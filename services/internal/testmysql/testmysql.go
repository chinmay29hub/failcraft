// Package testmysql starts a throwaway MySQL for integration tests.
package testmysql

import (
	"context"
	"database/sql"
	"encoding/json"
	"fmt"
	"net/url"
	"os"
	"os/exec"
	"strings"
	"testing"

	"github.com/go-sql-driver/mysql"
	"github.com/testcontainers/testcontainers-go"
	tclog "github.com/testcontainers/testcontainers-go/log"
	tcmysql "github.com/testcontainers/testcontainers-go/modules/mysql"
)

// Paths are relative to the test's package directory, services/internal/<pkg>.
const (
	imagesJSON = "../../../cli/internal/images/images.json"
	migration  = "../../../cli/internal/flashsale/migrations/mysql/001_init.sql"
	Database   = "failcraft_flashsale"
)

// Start runs the pinned mysql image with maxConnections slots, creates the user failcraft_app (password "test")
// and applies the CLI's MySQL migration. It returns a root *sql.DB for seeding and asserting and the app's
// FAILCRAFT_DSN (mysql://...). The container stops when the test ends.
func Start(t *testing.T, maxConnections int) (root *sql.DB, appDSN string) {
	t.Helper()
	ctx := context.Background()
	useDockerContext(ctx)
	ctr, err := tcmysql.Run(ctx, mysqlRef(t),
		testcontainers.WithLogger(tclog.TestLogger(t)),
		tcmysql.WithDatabase(Database), tcmysql.WithUsername("root"), tcmysql.WithPassword("root"),
		testcontainers.WithCmd("--max-connections="+fmt.Sprint(maxConnections+3), "--innodb-deadlock-detect=ON"),
	)
	testcontainers.CleanupContainer(t, ctr)
	if err != nil {
		t.Fatal(err)
	}
	dsn, err := ctr.ConnectionString(ctx, "multiStatements=true", "parseTime=true", "time_zone=%27%2B00%3A00%27")
	if err != nil {
		t.Fatal(err)
	}
	if root, err = sql.Open("mysql", dsn); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = root.Close() })
	ddl, err := os.ReadFile(migration)
	if err != nil {
		t.Fatal(err)
	}
	for _, q := range []string{string(ddl),
		"CREATE USER 'failcraft_app'@'%' IDENTIFIED BY 'test'",
		"GRANT SELECT, INSERT, UPDATE, DELETE ON " + Database + ".* TO 'failcraft_app'@'%'"} {
		if _, err := root.ExecContext(ctx, q); err != nil {
			t.Fatal(err)
		}
	}
	cfg, err := mysql.ParseDSN(dsn)
	if err != nil {
		t.Fatal(err)
	}
	u := url.URL{Scheme: "mysql", User: url.UserPassword("failcraft_app", "test"), Host: cfg.Addr, Path: "/" + Database}
	return root, u.String()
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

func mysqlRef(t *testing.T) string {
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
	if table["mysql"].Ref == "" {
		t.Fatalf("%s: no mysql ref", imagesJSON)
	}
	return table["mysql"].Ref
}
