package flashsale

import (
	"context"
	"embed"
	"encoding/json"
	"errors"
	"fmt"
	"net/url"
	"regexp"
	"sort"
	"strings"
	"time"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgconn"

	"github.com/chinmay29hub/failcraft/cli/internal/engine"
	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

//go:embed migrations/*.sql
var migrations embed.FS

const connectWindow = 10 * time.Second

var hexRE = regexp.MustCompile(`^[0-9a-f]{1,128}$`)

// SuperDSN is the DSN of the bootstrap superuser at a host:port. Both parts are escaped.
func SuperDSN(hostport, password string) string {
	u := url.URL{Scheme: "postgres", User: url.UserPassword("failcraft", password), Host: hostport, Path: "/failcraft", RawQuery: "sslmode=disable"}
	return u.String()
}

// Migrate prepares an empty (or already prepared) stock database: it creates the failcraft_app login role if
// it is missing, then runs the embedded schema, which also grants the role its table rights. It retries the
// connection for up to 10 s; a rejected password is returned at once.
func Migrate(ctx context.Context, superDSN, appPassword string) error {
	// The password is the one literal CREATE ROLE cannot take as a parameter, so it must be hex.
	if !hexRE.MatchString(appPassword) {
		return errors.New("migrate: the app password must be lowercase hex")
	}
	return migrateWith(ctx, superDSN, fmt.Sprintf(`DO $$ BEGIN
  IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname = 'failcraft_app') THEN
    CREATE ROLE failcraft_app LOGIN PASSWORD '%s';
  END IF;
END $$`, appPassword), nil)
}

// MigrateDistributedPG is Migrate for a PG-wire distributed database (YugabyteDB, CockroachDB): adminDSN names
// database failcraft, which it creates first (through the server's default database) when it is missing.
// CockroachDB's --insecure mode refuses passwords, so its app role is created without one; the server ignores the
// password the checkout sends.
func MigrateDistributedPG(ctx context.Context, tech, adminDSN, appPassword string) error {
	if !hexRE.MatchString(appPassword) {
		return errors.New("migrate: the app password must be lowercase hex")
	}
	u, err := url.Parse(adminDSN)
	if err != nil {
		return errors.New("migrate: bad admin DSN")
	}
	def := *u
	def.Path = map[string]string{"yugabyte": "/yugabyte", "cockroachdb": "/defaultdb"}[tech]
	conn, err := connect(ctx, def.String())
	if err != nil {
		return err
	}
	var exists bool
	if err = conn.QueryRow(ctx, "SELECT EXISTS (SELECT 1 FROM pg_database WHERE datname = 'failcraft')").Scan(&exists); err == nil && !exists {
		_, err = conn.Exec(ctx, "CREATE DATABASE failcraft")
	}
	_ = conn.Close(context.WithoutCancel(ctx))
	if err != nil {
		return fmt.Errorf("create database failcraft: %w", err)
	}
	if tech == "cockroachdb" {
		return migrateWith(ctx, adminDSN, "CREATE ROLE IF NOT EXISTS failcraft_app LOGIN", cockroachDDL)
	}
	return migrateWith(ctx, adminDSN, fmt.Sprintf(`DO $$ BEGIN IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname = 'failcraft_app') THEN
  CREATE ROLE failcraft_app LOGIN PASSWORD '%s'; END IF; END $$`, appPassword), nil) // PostgreSQL has no CREATE ROLE IF NOT EXISTS
}

// StoreAdminDSN is the DSN the CLI uses on a SQL store's published host:port: the bootstrap superuser of the Postgres
// container, or the default administrator of a distributed database (YugabyteDB: yugabyte/yugabyte; CockroachDB
// --insecure: root, no password). Both reach database failcraft.
func StoreAdminDSN(b Box, hostport string, s stack.Secrets) string {
	u := url.URL{Scheme: "postgres", User: url.UserPassword("failcraft", s.PGSuper), Host: hostport, Path: "/failcraft", RawQuery: "sslmode=disable"}
	switch techOf(b) {
	case "yugabyte":
		u.User = url.UserPassword("yugabyte", "yugabyte")
	case "cockroachdb":
		u.User = url.User("root")
	}
	return u.String()
}

// StoreRootDSN is MySQLRootDSN for any MySQL-wire store: TiDB and Vitess start with an empty root password.
func StoreRootDSN(b Box, hostport string, s stack.Secrets) string {
	if b.Kind == "distributed_sql" {
		return MySQLRootDSN(hostport, "")
	}
	return MySQLRootDSN(hostport, s.MySQLRoot)
}

// grantBlockRE is the migrations' guarded GRANT block: CockroachDB cannot GRANT inside a DO block.
var grantBlockRE = regexp.MustCompile(`(?s)DO \$\$ BEGIN IF EXISTS \(SELECT FROM pg_roles WHERE rolname = 'failcraft_app'\) THEN\n(.*?)END IF; END \$\$;`)

// cockroachDDL unwraps the grant blocks (the role exists by now) and makes bigserial a real sequence: by default it is
// unique_rowid(), whose 60-bit ids overflow the engine's u32 order ids (verified on v25.2).
func cockroachDDL(sql string) string {
	return "SET serial_normalization = sql_sequence;\n" + grantBlockRE.ReplaceAllString(sql, "$1")
}

func migrateWith(ctx context.Context, superDSN, createRole string, rewrite func(string) string) error {
	conn, err := connect(ctx, superDSN)
	if err != nil {
		return err
	}
	defer func() { _ = conn.Close(context.WithoutCancel(ctx)) }()
	if _, err := conn.Exec(ctx, createRole); err != nil {
		return fmt.Errorf("create the app role: %w", err)
	}
	files, err := migrations.ReadDir("migrations")
	if err != nil {
		return fmt.Errorf("list migrations: %w", err)
	}
	return pgx.BeginFunc(ctx, conn, func(tx pgx.Tx) error {
		for _, file := range files {
			sql, err := migrations.ReadFile("migrations/" + file.Name())
			if err != nil {
				return fmt.Errorf("read migration %s: %w", file.Name(), err)
			}
			script := string(sql)
			if rewrite != nil {
				script = rewrite(script)
			}
			// No arguments selects the simple protocol for multi-statement scripts.
			if _, err := tx.Exec(ctx, script); err != nil {
				return fmt.Errorf("run migration %s: %w", file.Name(), err)
			}
		}
		return nil
	})
}

// connect retries until the server accepts a connection, the window ends, or it refuses the credentials.
func connect(ctx context.Context, dsn string) (*pgx.Conn, error) {
	ctx, cancel := context.WithTimeout(ctx, connectWindow)
	defer cancel()
	for {
		conn, err := pgx.Connect(ctx, dsn)
		if err == nil {
			return conn, nil
		}
		if IsAuthError(err) {
			return nil, fmt.Errorf("connect to postgres: %w", err)
		}
		select {
		case <-ctx.Done():
			return nil, fmt.Errorf("connect to postgres: %w", err)
		case <-time.After(250 * time.Millisecond):
		}
	}
}

// IsAuthError reports whether err is Postgres rejecting the credentials (invalid password or authorization).
func IsAuthError(err error) bool {
	pgErr, ok := errors.AsType[*pgconn.PgError](err)
	return ok && (pgErr.Code == "28P01" || pgErr.Code == "28000")
}

// MetricID renders name{k="v",...} with the labels (k, v pairs) sorted by key, as the services and the model do.
func MetricID(name string, labels ...string) string {
	if len(labels) < 2 {
		return name
	}
	type kv struct{ k, v string }
	kvs := make([]kv, 0, len(labels)/2)
	for i := 0; i+1 < len(labels); i += 2 {
		kvs = append(kvs, kv{labels[i], labels[i+1]})
	}
	sort.Slice(kvs, func(i, j int) bool { return kvs[i].k < kvs[j].k })
	parts := make([]string, len(kvs))
	for i, p := range kvs {
		parts[i] = fmt.Sprintf("%s=%q", p.k, p.v)
	}
	return name + "{" + strings.Join(parts, ",") + "}"
}

// ResetForRun empties the stack's database for a new run: no orders, no idempotency keys (ids restart at 1),
// and exactly the scenario's SKUs at full stock.
func ResetForRun(ctx context.Context, conn *pgx.Conn, scenario json.RawMessage) error {
	return resetForLayout(ctx, conn, scenario, LayoutRow, 0, false)
}

// ResetForLayout clears managed async tables and seeds stock for the resolved strategy.
func ResetForLayout(ctx context.Context, conn *pgx.Conn, scenario json.RawMessage, layout Layout, buckets int) error {
	if _, err := stockRows(layout); err != nil {
		return err
	}
	if layout == LayoutBuckets && buckets < 1 {
		return errors.New("bucketed stock requires at least one bucket")
	}
	return resetForLayout(ctx, conn, scenario, layout, buckets, true)
}

func resetForLayout(ctx context.Context, conn *pgx.Conn, scenario json.RawMessage, layout Layout, buckets int, async bool) error {
	var sc struct {
		SKUs []struct {
			ID           string `json:"id"`
			Stock        int64  `json:"stock"`
			PerUserLimit *int32 `json:"per_user_limit"`
		} `json:"skus"`
	}
	if err := json.Unmarshal(scenario, &sc); err != nil {
		return fmt.Errorf("reset: scenario: %w", err)
	}
	restart := " RESTART IDENTITY"
	var version string
	if err := conn.QueryRow(ctx, "SELECT version()").Scan(&version); err == nil && strings.Contains(version, "CockroachDB") {
		restart = "" // no sequences behind its ids: nothing to restart, and the clause is a syntax error
	}
	tx, err := conn.Begin(ctx)
	if err != nil {
		return err
	}
	defer func() { _ = tx.Rollback(context.WithoutCancel(ctx)) }() // a no-op once committed
	truncate := "TRUNCATE orders, idempotency_keys" + restart
	if async {
		truncate = "TRUNCATE orders, idempotency_keys, units, stock_buckets, outbox" + restart
	}
	if _, err := tx.Exec(ctx, truncate); err != nil {
		return fmt.Errorf("reset: %w", err)
	}
	if _, err := tx.Exec(ctx, "DELETE FROM skus"); err != nil {
		return fmt.Errorf("reset: %w", err)
	}
	for _, s := range sc.SKUs {
		if _, err := tx.Exec(ctx, "INSERT INTO skus (id, stock, stock_initial, version, per_user_limit) VALUES ($1, $2, $2, 0, $3)",
			s.ID, s.Stock, s.PerUserLimit); err != nil {
			return fmt.Errorf("reset: insert sku %q: %w", s.ID, err)
		}
		if err := seedLayout(ctx, tx, layout, buckets, s.ID, s.Stock); err != nil {
			return fmt.Errorf("reset: seed sku %q: %w", s.ID, err)
		}
	}
	return tx.Commit(ctx)
}

// ClockOffset is the database clock minus the host clock, taken at the midpoint of one round trip.
func ClockOffset(ctx context.Context, conn *pgx.Conn) (time.Duration, error) {
	before := time.Now()
	var dbNow time.Time
	if err := conn.QueryRow(ctx, "SELECT clock_timestamp()").Scan(&dbNow); err != nil {
		return 0, fmt.Errorf("clock offset: %w", err)
	}
	after := time.Now()
	return dbNow.Sub(before.Add(after.Sub(before) / 2)), nil
}

// Gauges reads the run's database gauges: per SKU stock_remaining (the row), stock_true (initial stock minus
// the orders not cancelled) and oversold_units (confirmed beyond the initial stock), and db_connections of
// the store box (sessions of the checkout replicas).
func Gauges(ctx context.Context, conn *pgx.Conn, storeBox string) (map[string]float64, error) {
	rows, err := conn.Query(ctx, `SELECT s.id, s.stock, s.stock_initial,
  COALESCE(SUM(o.qty) FILTER (WHERE o.status <> 'cancelled'), 0), COALESCE(SUM(o.qty) FILTER (WHERE o.status = 'confirmed'), 0)
FROM skus s LEFT JOIN orders o ON o.sku = s.id GROUP BY s.id`)
	if err != nil {
		return nil, fmt.Errorf("gauges: %w", err)
	}
	out := map[string]float64{}
	for rows.Next() {
		var id string
		var stock, initial, live, confirmed int64
		if err := rows.Scan(&id, &stock, &initial, &live, &confirmed); err != nil {
			rows.Close()
			return nil, fmt.Errorf("gauges: %w", err)
		}
		out[MetricID("stock_remaining", "sku", id)] = float64(stock)
		out[MetricID("stock_true", "sku", id)] = float64(initial - live)
		out[MetricID("oversold_units", "sku", id)] = float64(max(0, confirmed-initial))
	}
	if err := rows.Err(); err != nil {
		return nil, fmt.Errorf("gauges: %w", err)
	}
	var conns int64
	err = conn.QueryRow(ctx, "SELECT count(*) FROM pg_stat_activity WHERE application_name = 'failcraft-checkout' AND datname = current_database()").Scan(&conns)
	if _, isPg := errors.AsType[*pgconn.PgError](err); err != nil && !isPg { // CockroachDB may lack pg_stat_activity: no connection gauge then
		return nil, fmt.Errorf("gauges: %w", err)
	}
	if err == nil {
		out[MetricID("db_connections", "box", storeBox)] = float64(conns)
	}
	return out, nil
}

// Snapshot reads the final skus and orders in one read-only REPEATABLE READ transaction, so both come from
// the same moment. Timestamps become nanoseconds since t0, with the database clock's offset from the host removed.
func Snapshot(ctx context.Context, conn *pgx.Conn, t0 time.Time, offset time.Duration) (engine.DbSnapshot, error) {
	return SnapshotForLayout(ctx, conn, t0, offset, LayoutRow, nil)
}

// SnapshotForLayout reads SQL stock for the strategy and attaches separately observed Valkey values.
func SnapshotForLayout(ctx context.Context, conn *pgx.Conn, t0 time.Time, offset time.Duration, layout Layout, cache map[string]int64) (engine.DbSnapshot, error) {
	ns := func(t time.Time) uint64 { return uint64(max(t.Add(-offset).Sub(t0), 0)) } //nolint:gosec // clamped at 0
	nsp := func(t *time.Time) *uint64 {
		if t == nil {
			return nil
		}
		v := ns(*t)
		return &v
	}
	snap := engine.DbSnapshot{SKUs: []engine.SkuRow{}, Orders: []engine.OrderRow{}}
	query, err := stockRows(layout)
	if err != nil {
		return snap, err
	}
	tx, err := conn.BeginTx(ctx, pgx.TxOptions{IsoLevel: pgx.RepeatableRead, AccessMode: pgx.ReadOnly})
	if err != nil {
		return snap, fmt.Errorf("snapshot: %w", err)
	}
	defer func() { _ = tx.Rollback(context.WithoutCancel(ctx)) }() // a no-op once committed
	rows, err := tx.Query(ctx, query)
	if err != nil {
		return snap, fmt.Errorf("snapshot: %w", err)
	}
	for rows.Next() {
		var s engine.SkuRow
		if err := rows.Scan(&s.ID, &s.StockInitial, &s.Stock); err != nil {
			rows.Close()
			return snap, fmt.Errorf("snapshot: %w", err)
		}
		if value, ok := cache[s.ID]; layout == LayoutKV && ok {
			s.Cache = &value
		}
		snap.SKUs = append(snap.SKUs, s)
	}
	if err := rows.Err(); err != nil {
		return snap, fmt.Errorf("snapshot: %w", err)
	}
	rows, err = tx.Query(ctx, `SELECT id, req, attempt, buyer, sku, qty, key, status, read_stock, wrote_stock, read_at, wrote_at,
  created_at, confirmed_at, payment_id FROM orders ORDER BY id`)
	if err != nil {
		return snap, fmt.Errorf("snapshot: %w", err)
	}
	for rows.Next() {
		var o engine.OrderRow
		var readAt, wroteAt, confirmedAt *time.Time
		var created time.Time
		var payment *string
		if err := rows.Scan(&o.ID, &o.Req, &o.Attempt, &o.Buyer, &o.SKU, &o.Qty, &o.Key, &o.Status, &o.ReadStock, &o.WroteStock,
			&readAt, &wroteAt, &created, &confirmedAt, &payment); err != nil {
			rows.Close()
			return snap, fmt.Errorf("snapshot: %w", err)
		}
		o.ReadNs, o.WroteNs, o.ConfirmedNs, o.CreatedNs = nsp(readAt), nsp(wroteAt), nsp(confirmedAt), ns(created)
		if payment != nil {
			o.Payment = *payment
		}
		snap.Orders = append(snap.Orders, o)
	}
	if err := rows.Err(); err != nil {
		return snap, fmt.Errorf("snapshot: %w", err)
	}
	if err := tx.Commit(ctx); err != nil {
		return snap, fmt.Errorf("snapshot: %w", err)
	}
	return snap, nil
}
