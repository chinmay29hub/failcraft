package main

import (
	"context"
	"encoding/json"
	"errors"
	"net/netip"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"

	"github.com/chinmay29hub/failcraft/cli/internal/assets"
	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

// A design whose store is a mysql box starts that box alone, migrates it as root through its published port,
// then starts the rest.
// mysqlDesignFile writes preset 1 with its postgres box swapped for a mysql box.
func mysqlDesignFile(t *testing.T) string { return storeDesignFile(t, "mysql", nil) }

// storeDesignFile swaps preset 1's postgres box for a box of kind with that kind's defaults plus extra fields.
func storeDesignFile(t *testing.T, kind string, extra map[string]any) string {
	t.Helper()
	simFS, err := assets.Sim(flashsale.SimID)
	if err != nil {
		t.Fatal(err)
	}
	_, raw, err := flashsale.ResolveDesign(simFS, "1")
	if err != nil {
		t.Fatal(err)
	}
	defaults, err := os.ReadFile("../../../testdata/flashsale/box-defaults.json")
	if err != nil {
		t.Fatal(err)
	}
	var dm map[string]map[string]any
	var design map[string]any
	if err := json.Unmarshal(defaults, &dm); err != nil {
		t.Fatal(err)
	}
	if err := json.Unmarshal(raw, &design); err != nil {
		t.Fatal(err)
	}
	for i, b := range design["boxes"].([]any) {
		if m := b.(map[string]any); m["kind"] == "postgres" {
			box := map[string]any{"id": "pg", "kind": kind}
			for k, v := range dm[kind] {
				box[k] = v
			}
			for k, v := range extra {
				box[k] = v
			}
			design["boxes"].([]any)[i] = box
		}
	}
	file := filepath.Join(t.TempDir(), "mysql-design.json")
	b, _ := json.Marshal(design)
	if err := os.WriteFile(file, b, 0o600); err != nil {
		t.Fatal(err)
	}
	return file
}

func TestUpMySQLMigratesAsRoot(t *testing.T) {
	e := newLifeEnv(t)
	file := mysqlDesignFile(t)
	e.docker.ps = strings.ReplaceAll(psWithPostgres, `"TargetPort":5432,"PublishedPort":55001`, `"TargetPort":3306,"PublishedPort":55003`)
	var rootDSN, appPW string
	e.a.migrateMySQL = func(_ context.Context, _, dsn, pw string) error { rootDSN, appPW = dsn, pw; return nil }
	if code := run([]string{"up", "flashsale", "--yes", "--no-ui", "--design", file}, e.a); code != 0 {
		t.Fatalf("exit %d, stderr: %s", code, e.errOut)
	}
	st, err := stack.LoadState(e.home, "flashsale")
	if err != nil {
		t.Fatal(err)
	}
	if want := flashsale.MySQLRootDSN("127.0.0.1:55003", st.Secrets.MySQLRoot); rootDSN != want || appPW != st.Secrets.MySQLApp {
		t.Errorf("migrated %q with %q, want %q with %q", rootDSN, appPW, want, st.Secrets.MySQLApp)
	}
	if len(e.migrations) != 0 {
		t.Errorf("the Postgres migration ran: %v", e.migrations)
	}
}

func ownMySQLEnv(t *testing.T) (*lifeEnv, *[]string) {
	e := newLifeEnv(t)
	var calls []string
	e.a.lookup = func(context.Context, string) ([]netip.Addr, error) { return nil, errors.New("no dns") }
	e.a.inspectOwnMySQL = func(context.Context, flashsale.OwnMySQL) (flashsale.OwnMySQLFacts, error) {
		return flashsale.OwnMySQLFacts{ServerVersion: "8.4.3", Schema: flashsale.SchemaAbsent}, nil
	}
	e.a.migrateOwnMySQL = func(context.Context, flashsale.OwnMySQL) error { calls = append(calls, "migrate"); return nil }
	e.a.purgeOwnMySQL = func(context.Context, flashsale.OwnMySQL) error { calls = append(calls, "purge"); return nil }
	return e, &calls
}

// --mysql migrates the user's server, starts no mysql container, and down --purge drops only our database.
func TestUpOwnMySQLThenDownPurge(t *testing.T) {
	e, calls := ownMySQLEnv(t)
	file := mysqlDesignFile(t)
	if code := run([]string{"up", "flashsale", "--yes", "--no-ui", "--design", file, "--mysql", "root:pw@tcp(127.0.0.1:3306)/"}, e.a); code != 0 {
		t.Fatalf("exit %d, stderr: %s", code, e.errOut)
	}
	st, err := stack.LoadState(e.home, "flashsale")
	if err != nil || st.OwnMySQL == "" {
		t.Fatalf("state %+v, %v", st, err)
	}
	compose, _ := os.ReadFile(stack.ComposePath(e.home, "flashsale"))
	if strings.Contains(string(compose), "mysql:") && strings.Contains(string(compose), "MYSQL_ROOT_PASSWORD") {
		t.Error("compose has a mysql container")
	}
	if len(e.migrations) != 0 || !slices.Equal(*calls, []string{"migrate"}) {
		t.Fatalf("migrations %v, calls %v", e.migrations, *calls)
	}
	if code := run([]string{"down", "flashsale", "--purge", "--yes"}, e.a); code != 0 {
		t.Fatalf("down exit %d, stderr: %s", code, e.errOut)
	}
	if !slices.Equal(*calls, []string{"migrate", "purge"}) {
		t.Errorf("calls %v", *calls)
	}
	if _, err := stack.LoadState(e.home, "flashsale"); !errors.Is(err, stack.ErrNoStack) {
		t.Errorf("state kept: %v", err)
	}
}

func TestUpOwnMySQLRefusals(t *testing.T) {
	file := mysqlDesignFile(t)
	for name, c := range map[string]struct {
		args []string
		want string
	}{
		"public host":   {[]string{"--design", file, "--mysql", "u:p@tcp(8.8.8.8:3306)/"}, "not a loopback or private"},
		"with postgres": {[]string{"--design", file, "--mysql", "u:p@tcp(127.0.0.1:3306)/", "--postgres", "postgres://x@localhost/db"}, "cannot be combined"},
		"no mysql box":  {[]string{"--design", "1", "--mysql", "u:p@tcp(127.0.0.1:3306)/"}, "needs a design"},
	} {
		e, calls := ownMySQLEnv(t)
		if code := run(append([]string{"up", "flashsale", "--yes", "--no-ui"}, c.args...), e.a); code != 2 || !strings.Contains(e.errOut.String(), c.want) {
			t.Errorf("%s: exit %d, stderr: %s", name, code, e.errOut)
		}
		if len(*calls) != 0 || len(e.docker.composeCalls()) != 0 {
			t.Errorf("%s: touched something: %v %v", name, *calls, e.docker.composeCalls())
		}
	}
}

// A TiDB store: the CLI starts it (and PD and TiKV behind it), migrates as the passwordless root on TiDB's port with tech tidb.
func TestUpTiDBMigratesAsPasswordlessRoot(t *testing.T) {
	e := newLifeEnv(t)
	file := storeDesignFile(t, "distributed_sql", map[string]any{"flavor": map[string]any{"kind": "tidb", "tso_time": map[string]any{"kind": "exponential", "mean_ns": 500000}}})
	e.docker.ps = strings.ReplaceAll(psWithPostgres, `"TargetPort":5432,"PublishedPort":55001`, `"TargetPort":4000,"PublishedPort":55004`)
	var tech, rootDSN string
	e.a.migrateMySQL = func(_ context.Context, tc, dsn, _ string) error { tech, rootDSN = tc, dsn; return nil }
	if code := run([]string{"up", "flashsale", "--yes", "--no-ui", "--design", file}, e.a); code != 0 {
		t.Fatalf("exit %d, stderr: %s", code, e.errOut)
	}
	if want := flashsale.MySQLRootDSN("127.0.0.1:55004", ""); tech != "tidb" || rootDSN != want {
		t.Errorf("migrated tech %q dsn %q, want tidb %q", tech, rootDSN, want)
	}
}
