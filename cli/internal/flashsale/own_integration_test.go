//go:build integration

package flashsale

import (
	"context"
	"encoding/json"
	"errors"
	"maps"
	"net/url"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/jackc/pgx/v5"

	"github.com/chinmay29hub/failcraft/cli/internal/testpg"
)

// ownDev starts a server holding database dev, where the non-superuser owner_t has CREATE and owns
// public.orders, public.skus and public.idempotency_keys with 3 rows each. It returns a superuser
// connection to dev and owner_t's checked DSN.
func ownDev(t *testing.T) (*pgx.Conn, OwnPostgres) {
	t.Helper()
	t.Parallel()
	ctx := t.Context()
	superDSN := testpg.Start(t)
	su := connectT(t, superDSN)
	for _, q := range []string{"CREATE ROLE owner_t LOGIN PASSWORD 'pw'", "CREATE DATABASE dev",
		"GRANT CREATE ON DATABASE dev TO owner_t"} {
		mustExec(t, su, q)
	}
	u, err := url.Parse(superDSN)
	if err != nil {
		t.Fatal(err)
	}
	u.Path = "/dev"
	dev := connectT(t, u.String())
	mustExec(t, dev, `CREATE TABLE public.orders (id int); INSERT INTO public.orders VALUES (1), (2), (3);
CREATE TABLE public.skus (id text); INSERT INTO public.skus VALUES ('a'), ('b'), ('c');
CREATE TABLE public.idempotency_keys (k text); INSERT INTO public.idempotency_keys VALUES ('x'), ('y'), ('z');
ALTER TABLE public.orders OWNER TO owner_t; ALTER TABLE public.skus OWNER TO owner_t;
ALTER TABLE public.idempotency_keys OWNER TO owner_t`)
	u.User = url.UserPassword("owner_t", "pw")
	o, err := ParseOwnPostgres(ctx, u.String(), SystemLookup)
	if err != nil {
		t.Fatal(err)
	}
	return dev, o
}

func connectT(t *testing.T, dsn string) *pgx.Conn {
	t.Helper()
	conn, err := pgx.Connect(t.Context(), dsn)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = conn.Close(context.Background()) })
	return conn
}

func mustExec(t *testing.T, conn *pgx.Conn, sql string) {
	t.Helper()
	if _, err := conn.Exec(t.Context(), sql); err != nil {
		t.Fatalf("%s: %v", sql, err)
	}
}

// assertPublicUntouched checks that the user's own tables still hold exactly their 3 rows.
func assertPublicUntouched(t *testing.T, dev *pgx.Conn) {
	t.Helper()
	for _, tbl := range []string{"public.orders", "public.skus", "public.idempotency_keys"} {
		var n int
		if err := dev.QueryRow(t.Context(), "SELECT count(*) FROM "+tbl).Scan(&n); err != nil {
			t.Fatalf("%s: %v", tbl, err)
		}
		if n != 3 {
			t.Errorf("%s holds %d rows, want 3", tbl, n)
		}
	}
}

func inspect(t *testing.T, o OwnPostgres) OwnFacts {
	t.Helper()
	f, err := InspectOwn(t.Context(), o)
	if err != nil {
		t.Fatal(err)
	}
	return f
}

func roles(t *testing.T, dev *pgx.Conn) []string {
	t.Helper()
	rows, err := dev.Query(t.Context(), "SELECT rolname FROM pg_roles ORDER BY rolname")
	if err != nil {
		t.Fatal(err)
	}
	names, err := pgx.CollectRows(rows, pgx.RowTo[string])
	if err != nil {
		t.Fatal(err)
	}
	return names
}

func schemaExists(t *testing.T, dev *pgx.Conn) bool {
	t.Helper()
	var ok bool
	if err := dev.QueryRow(t.Context(), "SELECT EXISTS (SELECT FROM pg_namespace WHERE nspname = $1)", OwnSchema).Scan(&ok); err != nil {
		t.Fatal(err)
	}
	return ok
}

func TestMigrateOwnCreatesMarkedSchemaOnly(t *testing.T) {
	dev, o := ownDev(t)
	ctx := t.Context()
	f := inspect(t, o)
	if f.Schema != SchemaAbsent || f.User != "owner_t" || f.Database != "dev" || !f.CanCreate ||
		f.VersionNum < 140000 || f.ServerVersion == "" || f.MaxConnections <= 0 || f.Connections < 2 { // dev, the superuser session, counts too
		t.Fatalf("facts before migrate: %+v", f)
	}
	if err := f.Refusal(); err != nil {
		t.Fatalf("Refusal() = %v", err)
	}
	before := roles(t, dev)
	if err := MigrateOwn(ctx, o); err != nil {
		t.Fatal(err)
	}
	if f := inspect(t, o); f.Schema != SchemaOurs {
		t.Fatalf("schema after migrate: %q", f.Schema)
	}
	rows, err := dev.Query(ctx, "SELECT tablename FROM pg_tables WHERE schemaname = $1 ORDER BY 1", OwnSchema)
	if err != nil {
		t.Fatal(err)
	}
	tables, err := pgx.CollectRows(rows, pgx.RowTo[string])
	if err != nil {
		t.Fatal(err)
	}
	if want := []string{"idempotency_keys", "orders", "skus"}; !slices.Equal(tables, want) {
		t.Errorf("tables in %s: %v, want %v", OwnSchema, tables, want)
	}
	if after := roles(t, dev); !slices.Equal(after, before) {
		t.Errorf("roles changed: %v -> %v", before, after)
	}
	assertPublicUntouched(t, dev)
	if err := MigrateOwn(ctx, o); err != nil {
		t.Fatalf("second MigrateOwn: %v", err)
	}
	assertPublicUntouched(t, dev)
}

func TestForeignSchemaIsRefused(t *testing.T) {
	dev, o := ownDev(t)
	ctx := t.Context()
	mustExec(t, dev, "CREATE SCHEMA failcraft_flashsale")
	f := inspect(t, o)
	if f.Schema != SchemaForeign {
		t.Fatalf("schema = %q, want foreign", f.Schema)
	}
	const want = "schema failcraft_flashsale already exists in dev and was not created by Failcraft; drop or rename it, or use another database"
	if err := f.Refusal(); !errors.Is(err, ErrOwnRefused) || err.Error() != want {
		t.Fatalf("Refusal() = %v", err)
	}
	for name, call := range map[string]func(context.Context, OwnPostgres) error{
		"MigrateOwn": MigrateOwn, "PurgeOwn": PurgeOwn,
		"ConnectOwn": func(ctx context.Context, o OwnPostgres) error { _, err := ConnectOwn(ctx, o); return err },
	} {
		if err := call(ctx, o); !errors.Is(err, ErrOwnRefused) || err.Error() != want {
			t.Errorf("%s = %v", name, err)
		}
	}
	if !schemaExists(t, dev) {
		t.Fatal("the foreign schema was dropped")
	}
	if f := inspect(t, o); f.Schema != SchemaForeign {
		t.Fatalf("schema after the refusals = %q, want foreign (unmarked)", f.Schema)
	}
	assertPublicUntouched(t, dev)
}

func TestNoCreatePrivilegeIsRefused(t *testing.T) {
	dev, o := ownDev(t)
	mustExec(t, dev, "REVOKE CREATE ON DATABASE dev FROM owner_t")
	f := inspect(t, o)
	if f.CanCreate || f.Schema != SchemaAbsent {
		t.Fatalf("facts: %+v", f)
	}
	err := f.Refusal()
	if !errors.Is(err, ErrOwnRefused) || !strings.Contains(err.Error(), "run GRANT CREATE ON DATABASE dev TO owner_t") {
		t.Fatalf("Refusal() = %v", err)
	}
	if err := MigrateOwn(t.Context(), o); !errors.Is(err, ErrOwnRefused) {
		t.Fatalf("MigrateOwn = %v", err)
	}
}

func TestConnectOwnGuards(t *testing.T) {
	_, o := ownDev(t)
	ctx := t.Context()
	if _, err := ConnectOwn(ctx, o); !errors.Is(err, ErrOwnRefused) ||
		!strings.Contains(err.Error(), "schema failcraft_flashsale is missing in dev") {
		t.Fatalf("before migrate: %v", err)
	}
	if err := MigrateOwn(ctx, o); err != nil {
		t.Fatal(err)
	}
	conn, err := ConnectOwn(ctx, o)
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = conn.Close(context.Background()) }()
	var schema, app string
	if err := conn.QueryRow(ctx, "SELECT current_schema(), current_setting('application_name')").Scan(&schema, &app); err != nil {
		t.Fatal(err)
	}
	if schema != OwnSchema || app != "failcraft-cli" {
		t.Fatalf("current_schema() = %q, application_name = %q", schema, app)
	}
}

func TestResetAndSnapshotStayInOurSchema(t *testing.T) {
	dev, o := ownDev(t)
	ctx := t.Context()
	if err := MigrateOwn(ctx, o); err != nil {
		t.Fatal(err)
	}
	conn, err := ConnectOwn(ctx, o)
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = conn.Close(context.Background()) }()
	raw, err := ResolveScenario(simFS(), "alibaba-2012-mini")
	if err != nil {
		t.Fatal(err)
	}
	var sc struct {
		SKUs []struct {
			ID    string `json:"id"`
			Stock int64  `json:"stock"`
		} `json:"skus"`
	}
	if err := json.Unmarshal(raw, &sc); err != nil || len(sc.SKUs) == 0 {
		t.Fatalf("scenario skus: %v (%d)", err, len(sc.SKUs))
	}
	if err := ResetForRun(ctx, conn, raw); err != nil {
		t.Fatal(err)
	}
	snap, err := Snapshot(ctx, conn, time.Now(), 0)
	if err != nil {
		t.Fatal(err)
	}
	want := map[string]int64{}
	for _, s := range sc.SKUs {
		want[s.ID] = s.Stock
	}
	got := map[string]int64{}
	for _, s := range snap.SKUs {
		got[s.ID] = s.Stock
		if s.StockInitial != uint64(s.Stock) { //nolint:gosec // full stock is positive
			t.Errorf("sku %s: stock %d of %d", s.ID, s.Stock, s.StockInitial)
		}
	}
	if !maps.Equal(got, want) || len(snap.Orders) != 0 {
		t.Fatalf("snapshot skus %v (want %v), %d orders", got, want, len(snap.Orders))
	}
	assertPublicUntouched(t, dev)
}

func TestPurgeOwnDropsOnlyOurs(t *testing.T) {
	dev, o := ownDev(t)
	ctx := t.Context()
	if err := MigrateOwn(ctx, o); err != nil {
		t.Fatal(err)
	}
	if err := PurgeOwn(ctx, o); err != nil {
		t.Fatal(err)
	}
	if schemaExists(t, dev) {
		t.Fatal("schema still exists after PurgeOwn")
	}
	assertPublicUntouched(t, dev)
	if err := PurgeOwn(ctx, o); err != nil {
		t.Fatalf("second PurgeOwn: %v", err)
	}
}
