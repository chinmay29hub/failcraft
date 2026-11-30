//go:build integration

package main

import (
	"context"
	"encoding/json"
	"net/url"
	"strings"
	"testing"
	"time"

	"github.com/jackc/pgx/v5"

	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
	"github.com/chinmay29hub/failcraft/cli/internal/testpg"
)

// ownServer starts a throwaway server with a database dev, a non-superuser owner_t and owner_t's own
// public.orders, public.skus and public.idempotency_keys (3 rows each), which must survive everything.
// It returns owner_t's DSN and a superuser connection to dev.
func ownServer(t *testing.T) (dsn string, dev *pgx.Conn) {
	t.Helper()
	superDSN := testpg.Start(t)      // skips without Docker
	const password = "own-pw-5f2c9e" //nolint:gosec // a throwaway role of this test
	su := pgConnect(t, superDSN)
	for _, q := range []string{"CREATE ROLE owner_t LOGIN PASSWORD '" + password + "'", "CREATE DATABASE dev",
		"GRANT CREATE ON DATABASE dev TO owner_t"} {
		pgExec(t, su, q)
	}
	u, err := url.Parse(superDSN)
	if err != nil {
		t.Fatal(err)
	}
	u.Path = "/dev"
	dev = pgConnect(t, u.String())
	pgExec(t, dev, `CREATE TABLE public.orders (id int); INSERT INTO public.orders VALUES (1), (2), (3);
CREATE TABLE public.skus (id text); INSERT INTO public.skus VALUES ('a'), ('b'), ('c');
CREATE TABLE public.idempotency_keys (k text); INSERT INTO public.idempotency_keys VALUES ('x'), ('y'), ('z');
ALTER TABLE public.orders OWNER TO owner_t; ALTER TABLE public.skus OWNER TO owner_t;
ALTER TABLE public.idempotency_keys OWNER TO owner_t`)
	u.User = url.UserPassword("owner_t", password)
	return u.String(), dev
}

// ownPublicUntouched fails unless owner_t's three public tables still hold their 3 rows.
func ownPublicUntouched(t *testing.T, dev *pgx.Conn) {
	t.Helper()
	for _, tbl := range []string{"public.orders", "public.skus", "public.idempotency_keys"} {
		var n int
		if err := dev.QueryRow(t.Context(), "SELECT count(*) FROM "+tbl).Scan(&n); err != nil || n != 3 {
			t.Errorf("%s: %d rows, %v", tbl, n, err)
		}
	}
}

// TestOwnInstanceUpDown brings preset 04 up on a throwaway server's database dev as the non-superuser owner_t,
// whose own public tables must survive everything.
func TestOwnInstanceUpDown(t *testing.T) {
	ctx := t.Context()
	dsn, dev := ownServer(t)
	const password = "own-pw-5f2c9e" //nolint:gosec // the role of ownServer

	t.Setenv("FAILCRAFT_HOME", t.TempDir())
	const project = "failcraft-it-own"
	t.Setenv("FAILCRAFT_PROJECT", project)
	a, out, errOut := realApp()
	a.lookup, a.inspectOwn, a.migrateOwn, a.purgeOwn = flashsale.SystemLookup, flashsale.InspectOwn, flashsale.MigrateOwn, flashsale.PurgeOwn
	t.Cleanup(func() { // runs before testpg's cleanup: never leave containers behind
		_ = a.docker.ComposeDown(context.Background(), project, true)
	})
	mustRun := func(args ...string) {
		t.Helper()
		if code := run(args, a); code != 0 {
			t.Fatalf("%v: exit %d\nstdout:\n%s\nstderr:\n%s", args, code, out, errOut)
		}
	}

	up := []string{"up", "flashsale", "--design", "4", "--postgres", dsn, "--yes", "--no-ui"}
	mustRun(up...)
	pctx, cancel := context.WithTimeout(ctx, 30*time.Second)
	defer cancel()
	cs, err := a.docker.ComposePs(pctx, project)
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
		if c.Service == "pg" {
			t.Errorf("a postgres container runs: %+v", c)
		}
	}

	mustRun("down")
	if !ownSchemaExists(t, dev) {
		t.Fatal("down dropped the schema")
	}
	mustRun(up...)
	mustRun("down", "--purge", "--yes")
	if ownSchemaExists(t, dev) {
		t.Fatal("down --purge kept the schema")
	}
	ownPublicUntouched(t, dev)
	for _, line := range strings.Split(out.String()+errOut.String(), "\n") {
		if strings.Contains(line, password) {
			t.Errorf("an output line holds the password: %s", line)
		}
	}
}

// TestOwnInstanceRunJudges runs preset 01 against the user's own server: its key effect (oversold) must show.
func TestOwnInstanceRunJudges(t *testing.T) {
	dsn, dev := ownServer(t)
	t.Setenv("FAILCRAFT_HOME", t.TempDir())
	const project = "failcraft-it-own-run"
	t.Setenv("FAILCRAFT_PROJECT", project)
	a, out, errOut := realApp()
	a.lookup, a.inspectOwn, a.migrateOwn, a.purgeOwn = flashsale.SystemLookup, flashsale.InspectOwn, flashsale.MigrateOwn, flashsale.PurgeOwn
	t.Cleanup(func() { _ = a.docker.ComposeDown(context.Background(), project, true) })
	if code := run([]string{"up", "flashsale", "--design", "1", "--postgres", dsn, "--yes", "--no-ui"}, a); code != 0 {
		t.Fatalf("up: exit %d\nstdout:\n%s\nstderr:\n%s", code, out, errOut)
	}
	ids := func() (minID, maxID, n int64) { // of the user's server, schema failcraft_flashsale
		q := "SELECT coalesce(min(id), 0), coalesce(max(id), 0), count(*) FROM " + flashsale.OwnSchema + ".orders"
		if err := dev.QueryRow(t.Context(), q).Scan(&minID, &maxID, &n); err != nil {
			t.Fatal(err)
		}
		return
	}
	var maxIDs [2]int64
	for i := range 2 {
		out.Reset()
		errOut.Reset()
		if code := run([]string{"run", "--duration-ms", "3000", "--seed", "2a", "--max-lag", "500ms", "--json"}, a); code != 0 {
			t.Fatalf("run %d: exit %d\nstderr:\n%s", i+1, code, errOut)
		}
		var rf struct {
			Summary struct {
				SimSummary struct {
					Checks []struct {
						ID, Status string
						Witnesses  [][]uint64
					} `json:"checks"`
				} `json:"sim_summary"`
			} `json:"summary"`
			Environment struct {
				OwnPostgres string            `json:"own_postgres"`
				Images      map[string]string `json:"images"`
			} `json:"environment"`
		}
		if err := json.Unmarshal(out.Bytes(), &rf); err != nil {
			t.Fatalf("run %d: stdout is not a run file: %v\n%.500s", i+1, err, out)
		}
		oversold := false
		for _, c := range rf.Summary.SimSummary.Checks {
			if c.ID == "oversold" {
				oversold = true
				if c.Status != "fail" || len(c.Witnesses) == 0 {
					t.Errorf("run %d: oversold is %s with %d witnesses, want fail with at least one", i+1, c.Status, len(c.Witnesses))
				}
			}
		}
		if !oversold {
			t.Errorf("run %d: no oversold check", i+1)
		}
		if rf.Environment.OwnPostgres == "" {
			t.Errorf("run %d: environment.own_postgres is empty", i+1)
		}
		if _, ok := rf.Environment.Images["postgres"]; ok {
			t.Errorf("run %d: environment.images has a postgres entry: %v", i+1, rf.Environment.Images)
		}
		minID, maxID, n := ids()
		if n == 0 || minID != 1 {
			t.Errorf("run %d: %s.orders has %d rows, first id %d", i+1, flashsale.OwnSchema, n, minID)
		}
		maxIDs[i] = maxID
	}
	// With no reset, run 2 would carry on from run 1's last id and end near twice as high.
	if maxIDs[1]*2 > maxIDs[0]*3 {
		t.Errorf("run 2 did not start clean: highest order id %d after run 1, %d after run 2", maxIDs[0], maxIDs[1])
	}
	ownPublicUntouched(t, dev)
	if strings.Contains(out.String()+errOut.String(), "own-pw-5f2c9e") {
		t.Error("the output holds the password")
	}
}

func pgConnect(t *testing.T, dsn string) *pgx.Conn {
	t.Helper()
	conn, err := pgx.Connect(t.Context(), dsn)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = conn.Close(context.Background()) })
	return conn
}

func pgExec(t *testing.T, conn *pgx.Conn, sql string) {
	t.Helper()
	if _, err := conn.Exec(t.Context(), sql); err != nil {
		t.Fatalf("%s: %v", sql, err)
	}
}

func ownSchemaExists(t *testing.T, dev *pgx.Conn) bool {
	t.Helper()
	var ok bool
	if err := dev.QueryRow(t.Context(), "SELECT EXISTS (SELECT FROM pg_namespace WHERE nspname = $1)", flashsale.OwnSchema).Scan(&ok); err != nil {
		t.Fatal(err)
	}
	return ok
}
