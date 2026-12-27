package flashsale

import (
	"cmp"
	"context"
	"database/sql"
	"embed"
	"encoding/json"
	"errors"
	"fmt"
	"net/url"
	"time"

	"github.com/go-sql-driver/mysql"

	"github.com/chinmay29hub/failcraft/cli/internal/engine"
)

//go:embed migrations/mysql/*.sql
var mysqlMigrations embed.FS

// MySQLDatabase is the database of the managed MySQL container (and the only one Failcraft touches in a MySQL).
const MySQLDatabase = "failcraft_flashsale"

// mysqlAppUser is the checkout's login; Gauges counts its sessions as db_connections.
const mysqlAppUser = "failcraft_app"

// runLock is the named lock one run holds for its length (the MySQL counterpart of the Postgres advisory lock).
const runLock = "failcraft-run"

// MySQLRootDSN is the driver DSN of root at host:port: UTC session, parsed times, multi-statement scripts.
func MySQLRootDSN(hostport, password string) string {
	c := mysql.NewConfig()
	c.User, c.Passwd, c.Net, c.Addr, c.DBName = "root", password, "tcp", hostport, MySQLDatabase
	c.ParseTime, c.MultiStatements = true, true
	c.Params = map[string]string{"time_zone": "'+00:00'"}
	return c.FormatDSN()
}

// MigrateMySQL creates the failcraft_app user if it is missing, grants it the database and runs the embedded
// schema. It retries the connection for up to 10 s; a rejected password is returned at once.
func MigrateMySQL(ctx context.Context, rootDSN, appPassword string) error {
	return MigrateMySQLTech(ctx, "mysql", rootDSN, appPassword)
}

// MigrateMySQLTech is MigrateMySQL for any MySQL-wire store. TiDB has no pre-created database, so it is made first.
// Vitess (vttestserver) has the keyspace as its database and no accounts: it gets the schema only.
func MigrateMySQLTech(ctx context.Context, tech, rootDSN, appPassword string) error {
	if !hexRE.MatchString(appPassword) { // CREATE USER cannot take the password as a parameter
		return errors.New("migrate: the app password must be lowercase hex")
	}
	if tech == "tidb" {
		cfg, err := mysql.ParseDSN(rootDSN)
		if err != nil {
			return errors.New("migrate: bad root DSN")
		}
		cfg.DBName = ""
		boot, err := sql.Open("mysql", cfg.FormatDSN())
		if err != nil {
			return err
		}
		err = waitMySQL(ctx, boot)
		if err == nil {
			_, err = boot.ExecContext(ctx, "CREATE DATABASE IF NOT EXISTS "+MySQLDatabase)
		}
		_ = boot.Close()
		if err != nil {
			return fmt.Errorf("create database %s: %w", MySQLDatabase, err)
		}
	}
	db, err := sql.Open("mysql", rootDSN)
	if err != nil {
		return err
	}
	defer func() { _ = db.Close() }()
	if err := waitMySQL(ctx, db); err != nil {
		return err
	}
	files, err := mysqlMigrations.ReadDir("migrations/mysql")
	if err != nil {
		return fmt.Errorf("list migrations: %w", err)
	}
	for _, file := range files {
		ddl, err := mysqlMigrations.ReadFile("migrations/mysql/" + file.Name())
		if err != nil {
			return fmt.Errorf("read migration %s: %w", file.Name(), err)
		}
		if _, err := db.ExecContext(ctx, string(ddl)); err != nil {
			return fmt.Errorf("run migration %s: %w", file.Name(), err)
		}
	}
	if tech == "vitess" {
		return nil
	}
	for _, q := range []string{
		fmt.Sprintf("CREATE USER IF NOT EXISTS '%s'@'%%' IDENTIFIED BY '%s'", mysqlAppUser, appPassword),
		fmt.Sprintf("GRANT SELECT, INSERT, UPDATE, DELETE ON %s.* TO '%s'@'%%'", MySQLDatabase, mysqlAppUser),
	} {
		if _, err := db.ExecContext(ctx, q); err != nil {
			return fmt.Errorf("create the app user: %w", err)
		}
	}
	return nil
}

func waitMySQL(ctx context.Context, db *sql.DB) error {
	ctx, cancel := context.WithTimeout(ctx, connectWindow)
	defer cancel()
	for {
		err := db.PingContext(ctx)
		if err == nil {
			return nil
		}
		if IsMySQLAuthError(err) {
			return fmt.Errorf("connect to mysql: %w", err)
		}
		select {
		case <-ctx.Done():
			return fmt.Errorf("connect to mysql: %w", err)
		case <-time.After(250 * time.Millisecond):
		}
	}
}

// IsMySQLAuthError reports whether err is MySQL rejecting the credentials (1045 access denied).
func IsMySQLAuthError(err error) bool {
	var me *mysql.MySQLError
	return errors.As(err, &me) && me.Number == 1045
}

// MySQLClient is the run's view of a MySQL store: reset, gauges, snapshot and the run lock. It is the
// MySQL counterpart of the pgx.Conn the Postgres path passes around.
type MySQLClient struct {
	db      *sql.DB
	lock    *sql.Conn
	appUser string // whose sessions Gauges counts as db_connections; "" = mysqlAppUser // the named lock lives as long as this connection
}

// OpenMySQL connects as root.
func OpenMySQL(ctx context.Context, rootDSN string) (*MySQLClient, error) {
	db, err := sql.Open("mysql", rootDSN)
	if err != nil {
		return nil, err
	}
	if err := db.PingContext(ctx); err != nil {
		_ = db.Close()
		return nil, fmt.Errorf("connect to mysql: %w", err)
	}
	return &MySQLClient{db: db}, nil
}

// CountUser makes Gauges count the sessions of user (an own instance has no failcraft_app).
func (c *MySQLClient) CountUser(user string) { c.appUser = user }

func (c *MySQLClient) Close() error {
	c.Unlock(context.Background())
	return c.db.Close()
}

// Ping reports whether the server still answers.
func (c *MySQLClient) Ping(ctx context.Context) error { return c.db.PingContext(ctx) }

// Lock takes the run lock without waiting; false means another run holds it.
func (c *MySQLClient) Lock(ctx context.Context) (bool, error) {
	conn, err := c.db.Conn(ctx)
	if err != nil {
		return false, err
	}
	var got sql.NullInt64
	if err := conn.QueryRowContext(ctx, "SELECT GET_LOCK(?, 0)", runLock).Scan(&got); err != nil || got.Int64 != 1 {
		_ = conn.Close()
		return false, err
	}
	c.lock = conn
	return true, nil
}

// Unlock releases the run lock; a no-op without one.
func (c *MySQLClient) Unlock(ctx context.Context) {
	if c.lock == nil {
		return
	}
	_, _ = c.lock.ExecContext(context.WithoutCancel(ctx), "SELECT RELEASE_LOCK(?)", runLock)
	_ = c.lock.Close()
	c.lock = nil
}

// Reset empties the database for a new run: no orders, no idempotency keys (ids restart at 1), and exactly
// the scenario's SKUs at full stock.
func (c *MySQLClient) Reset(ctx context.Context, scenario json.RawMessage) error {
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
	for _, q := range []string{"TRUNCATE TABLE orders", "TRUNCATE TABLE idempotency_keys", "DELETE FROM skus"} { // TRUNCATE restarts AUTO_INCREMENT
		if _, err := c.db.ExecContext(ctx, q); err != nil {
			return fmt.Errorf("reset: %w", err)
		}
	}
	for _, s := range sc.SKUs {
		if _, err := c.db.ExecContext(ctx, "INSERT INTO skus (id, stock, stock_initial, version, per_user_limit) VALUES (?, ?, ?, 0, ?)",
			s.ID, s.Stock, s.Stock, s.PerUserLimit); err != nil {
			return fmt.Errorf("reset: insert sku %q: %w", s.ID, err)
		}
	}
	return nil
}

// ClockOffset is the database clock minus the host clock, taken at the midpoint of one round trip.
func (c *MySQLClient) ClockOffset(ctx context.Context) (time.Duration, error) {
	before := time.Now()
	var dbNow time.Time
	if err := c.db.QueryRowContext(ctx, "SELECT SYSDATE(6)").Scan(&dbNow); err != nil {
		return 0, fmt.Errorf("clock offset: %w", err)
	}
	after := time.Now()
	return dbNow.Sub(before.Add(after.Sub(before) / 2)), nil
}

// Gauges reads the same gauges as the Postgres Gauges: stock_remaining, stock_true and oversold_units per
// SKU, and db_connections of the store box (sessions of the app user).
func (c *MySQLClient) Gauges(ctx context.Context, storeBox string) (map[string]float64, error) {
	rows, err := c.db.QueryContext(ctx, `SELECT s.id, s.stock, s.stock_initial,
  CAST(COALESCE(SUM(CASE WHEN o.status <> 'cancelled' THEN o.qty END), 0) AS SIGNED),
  CAST(COALESCE(SUM(CASE WHEN o.status = 'confirmed' THEN o.qty END), 0) AS SIGNED)
FROM skus s LEFT JOIN orders o ON o.sku = s.id GROUP BY s.id, s.stock, s.stock_initial`)
	if err != nil {
		return nil, fmt.Errorf("gauges: %w", err)
	}
	defer func() { _ = rows.Close() }()
	out := map[string]float64{}
	for rows.Next() {
		var id string
		var stock, initial, live, confirmed int64
		if err := rows.Scan(&id, &stock, &initial, &live, &confirmed); err != nil {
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
	// Vitess has no processlist: a server that answers with an error just has no connection gauge.
	err = c.db.QueryRowContext(ctx, "SELECT COUNT(*) FROM information_schema.processlist WHERE user = ?", cmp.Or(c.appUser, mysqlAppUser)).Scan(&conns)
	var me *mysql.MySQLError
	if err != nil && !errors.As(err, &me) {
		return nil, fmt.Errorf("gauges: %w", err)
	}
	if err == nil {
		out[MetricID("db_connections", "box", storeBox)] = float64(conns)
	}
	return out, nil
}

// Snapshot reads the final skus and orders in one read-only REPEATABLE READ transaction. Timestamps become
// nanoseconds since t0, with the database clock's offset from the host removed.
func (c *MySQLClient) Snapshot(ctx context.Context, t0 time.Time, offset time.Duration) (engine.DbSnapshot, error) {
	ns := func(t time.Time) uint64 { return uint64(max(t.Add(-offset).Sub(t0), 0)) } //nolint:gosec // clamped at 0
	nsp := func(t sql.NullTime) *uint64 {
		if !t.Valid {
			return nil
		}
		v := ns(t.Time)
		return &v
	}
	snap := engine.DbSnapshot{SKUs: []engine.SkuRow{}, Orders: []engine.OrderRow{}}
	tx, err := c.db.BeginTx(ctx, &sql.TxOptions{Isolation: sql.LevelRepeatableRead}) // not ReadOnly: TiDB rejects START TRANSACTION READ ONLY
	if err != nil {
		return snap, fmt.Errorf("snapshot: %w", err)
	}
	defer func() { _ = tx.Rollback() }() // a no-op once committed
	rows, err := tx.QueryContext(ctx, "SELECT id, stock_initial, stock FROM skus ORDER BY id")
	if err != nil {
		return snap, fmt.Errorf("snapshot: %w", err)
	}
	for rows.Next() {
		var s engine.SkuRow
		if err := rows.Scan(&s.ID, &s.StockInitial, &s.Stock); err != nil {
			_ = rows.Close()
			return snap, fmt.Errorf("snapshot: %w", err)
		}
		snap.SKUs = append(snap.SKUs, s)
	}
	if err := rows.Err(); err != nil {
		return snap, fmt.Errorf("snapshot: %w", err)
	}
	rows, err = tx.QueryContext(ctx, "SELECT id, req, attempt, buyer, sku, qty, `key`, status, read_stock, wrote_stock, read_at, wrote_at,"+
		" created_at, confirmed_at, payment_id FROM orders ORDER BY id")
	if err != nil {
		return snap, fmt.Errorf("snapshot: %w", err)
	}
	for rows.Next() {
		var o engine.OrderRow
		var readStock, wroteStock sql.NullInt64
		var readAt, wroteAt, confirmedAt sql.NullTime
		var created time.Time
		var payment sql.NullString
		if err := rows.Scan(&o.ID, &o.Req, &o.Attempt, &o.Buyer, &o.SKU, &o.Qty, &o.Key, &o.Status, &readStock, &wroteStock,
			&readAt, &wroteAt, &created, &confirmedAt, &payment); err != nil {
			_ = rows.Close()
			return snap, fmt.Errorf("snapshot: %w", err)
		}
		if readStock.Valid {
			o.ReadStock = &readStock.Int64
		}
		if wroteStock.Valid {
			o.WroteStock = &wroteStock.Int64
		}
		o.ReadNs, o.WroteNs, o.ConfirmedNs, o.CreatedNs = nsp(readAt), nsp(wroteAt), nsp(confirmedAt), ns(created)
		o.Payment = payment.String
		snap.Orders = append(snap.Orders, o)
	}
	if err := rows.Err(); err != nil {
		return snap, fmt.Errorf("snapshot: %w", err)
	}
	if err := tx.Commit(); err != nil {
		return snap, fmt.Errorf("snapshot: %w", err)
	}
	return snap, nil
}

// MySQLDSNForCheckout is FAILCRAFT_DSN for a checkout: mysql://failcraft_app:<password>@host:port/failcraft_flashsale.
func MySQLDSNForCheckout(hostport, password string) string {
	return mysqlDSNFor(mysqlAppUser, hostport, password)
}

func mysqlDSNFor(user, hostport, password string) string {
	u := url.URL{Scheme: "mysql", User: url.UserPassword(user, password), Host: hostport, Path: "/" + MySQLDatabase}
	return u.String()
}

// StoreBoxID is the id of the design's SQL stock store: its postgres box, else mysql, else distributed_sql.
func StoreBoxID(d Design) string {
	for _, kind := range sqlStoreKinds {
		if ids := d.IDsOfKind(kind); len(ids) > 0 {
			return ids[0]
		}
	}
	return ""
}

// Box returns the design's box with the id.
func (d Design) Box(id string) (Box, bool) {
	for _, b := range d.Boxes {
		if b.ID == id {
			return b, true
		}
	}
	return Box{}, false
}

// TechOf, StorePort and IsMySQLWire expose a store box's technology, published port and wire to the CLI.
func TechOf(b Box) string { return techOf(b) }
func StorePort(b Box) int {
	if PostgresReplicas(b) > 0 {
		return storePort("postgres", "patroni") // the Docker target; the Kubernetes path does not publish a store port
	}
	return storePort(b.Kind, techOf(b))
}
func IsMySQLWire(b Box) bool { return isMySQLFamily(b) }
