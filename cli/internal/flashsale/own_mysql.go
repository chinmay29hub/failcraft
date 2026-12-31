package flashsale

import (
	"context"
	"database/sql"
	"fmt"
	"net"
	"net/netip"
	"strconv"
	"strings"

	"github.com/go-sql-driver/mysql"
)

// ownMySQLMarker is the table that marks MySQLDatabase as created by Failcraft (MySQL has no schema comment).
const ownMySQLMarker = "failcraft_marker"

// OwnMySQL is a checked --mysql DSN: one TCP host whose every address is loopback or private.
type OwnMySQL struct {
	DSN            string     // as given; saved in state
	Host           string     // as typed, for display
	Addr           netip.Addr // the checked address; the CLI and the containers both connect here
	Port           uint16
	User, Password string
	Loopback       bool
}

// ParseOwnMySQL parses dsn (go-sql-driver form) and applies the own-instance address policy. The database in
// the DSN is ignored: Failcraft works only in MySQLDatabase. No error it returns contains the password.
func ParseOwnMySQL(ctx context.Context, dsn string, lookup Lookup) (OwnMySQL, error) {
	c, err := mysql.ParseDSN(dsn)
	if err != nil {
		return OwnMySQL{}, refusedError{"--mysql: cannot parse the connection string (want user:password@tcp(host:port)/)"}
	}
	if c.Net != "tcp" {
		return OwnMySQL{}, refusedError{"--mysql: only tcp hosts work (a unix socket cannot be reached from containers)"}
	}
	host, port, err := net.SplitHostPort(c.Addr)
	if err != nil {
		return OwnMySQL{}, refusedError{"--mysql: give exactly one host:port"}
	}
	p, err := strconv.ParseUint(port, 10, 16)
	if err != nil {
		return OwnMySQL{}, refusedError{"--mysql: bad port " + port}
	}
	addr, err := checkHost(ctx, host, lookup, "--mysql")
	if err != nil {
		return OwnMySQL{}, err
	}
	return OwnMySQL{DSN: dsn, Host: host, Addr: addr, Port: uint16(p), User: c.User, Password: c.Passwd, Loopback: addr.IsLoopback()}, nil
}

// ContainerHost is the host the stack's containers dial.
func (o OwnMySQL) ContainerHost() string {
	if o.Loopback {
		return "host.docker.internal"
	}
	return o.Addr.String()
}

// Display is "user@host:port"; it never shows the password.
func (o OwnMySQL) Display() string {
	return o.User + "@" + net.JoinHostPort(o.Host, strconv.Itoa(int(o.Port)))
}

// DSN is the driver DSN at the checked address (no second DNS lookup), in db ("" = none).
func (o OwnMySQL) dsn(db string) string {
	c := mysql.NewConfig()
	c.User, c.Passwd, c.Net, c.Addr, c.DBName = o.User, o.Password, "tcp", net.JoinHostPort(o.Addr.String(), strconv.Itoa(int(o.Port))), db
	c.ParseTime, c.MultiStatements = true, true
	c.Params = map[string]string{"time_zone": "'+00:00'"}
	return c.FormatDSN()
}

// ClientDSN is the DSN of the run's client: the own user, in MySQLDatabase.
func (o OwnMySQL) ClientDSN() string { return o.dsn(MySQLDatabase) }

// OwnMySQLFacts is what InspectOwnMySQL learns about an own instance.
type OwnMySQLFacts struct {
	User, ServerVersion string
	Schema              SchemaState // of MySQLDatabase
}

func ownMySQLOpen(ctx context.Context, o OwnMySQL, db string) (*sql.DB, error) {
	d, err := sql.Open("mysql", o.dsn(db))
	if err != nil {
		return nil, err
	}
	if err := d.PingContext(ctx); err != nil {
		_ = d.Close()
		return nil, fmt.Errorf("connect to %s: %w", o.Display(), err)
	}
	return d, nil
}

func inspectMySQL(ctx context.Context, d *sql.DB) (OwnMySQLFacts, error) {
	var f OwnMySQLFacts
	if err := d.QueryRowContext(ctx, "SELECT CURRENT_USER(), VERSION()").Scan(&f.User, &f.ServerVersion); err != nil {
		return f, fmt.Errorf("inspect the own mysql: %w", err)
	}
	var n int
	if err := d.QueryRowContext(ctx, "SELECT COUNT(*) FROM information_schema.schemata WHERE schema_name = ?", MySQLDatabase).Scan(&n); err != nil {
		return f, fmt.Errorf("inspect the own mysql: %w", err)
	}
	f.Schema = SchemaAbsent
	if n > 0 {
		f.Schema = SchemaForeign
		if err := d.QueryRowContext(ctx, "SELECT COUNT(*) FROM information_schema.tables WHERE table_schema = ? AND table_name = ?",
			MySQLDatabase, ownMySQLMarker).Scan(&n); err != nil {
			return f, fmt.Errorf("inspect the own mysql: %w", err)
		}
		if n > 0 {
			f.Schema = SchemaOurs
		}
	}
	return f, nil
}

// InspectOwnMySQL connects and reads the facts; it changes nothing.
func InspectOwnMySQL(ctx context.Context, o OwnMySQL) (OwnMySQLFacts, error) {
	ctx, cancel := context.WithTimeout(ctx, ownConnectTimeout)
	defer cancel()
	d, err := ownMySQLOpen(ctx, o, "")
	if err != nil {
		return OwnMySQLFacts{}, err
	}
	defer func() { _ = d.Close() }()
	return inspectMySQL(ctx, d)
}

func foreignMySQLRefusal() error {
	return refusedError{fmt.Sprintf("database %s already exists and was not created by Failcraft; drop or rename it", MySQLDatabase)}
}

// Refusal is nil when Failcraft may use the instance. MariaDB and MySQL before 8.0.16 (CHECK enforcement) are refused.
func (f OwnMySQLFacts) Refusal() error {
	var maj, min, pat int
	_, _ = fmt.Sscanf(f.ServerVersion, "%d.%d.%d", &maj, &min, &pat)
	if strings.Contains(strings.ToLower(f.ServerVersion), "mariadb") || maj < 8 || (maj == 8 && min == 0 && pat < 16) {
		return refusedError{fmt.Sprintf("MySQL %s is not supported: real mode needs MySQL 8.0.16 or newer", f.ServerVersion)}
	}
	if f.Schema == SchemaForeign {
		return foreignMySQLRefusal()
	}
	return nil
}

// MigrateOwnMySQL creates MySQLDatabase (marked) and the stock tables in it, after the Refusal checks. It never
// creates a user and touches nothing outside the database. Running it again is a no-op.
func MigrateOwnMySQL(ctx context.Context, o OwnMySQL) error {
	d, err := ownMySQLOpen(ctx, o, "")
	if err != nil {
		return err
	}
	defer func() { _ = d.Close() }()
	f, err := inspectMySQL(ctx, d)
	if err != nil {
		return err
	}
	if err := f.Refusal(); err != nil {
		return err
	}
	if f.Schema == SchemaAbsent {
		if _, err := d.ExecContext(ctx, "CREATE DATABASE "+MySQLDatabase); err != nil {
			return fmt.Errorf("create database %s in %s (does the user have CREATE?): %w", MySQLDatabase, o.Display(), err)
		}
	}
	db, err := ownMySQLOpen(ctx, o, MySQLDatabase)
	if err != nil {
		return err
	}
	defer func() { _ = db.Close() }()
	ddl, err := mysqlMigrations.ReadFile("migrations/mysql/001_init.sql")
	if err != nil {
		return fmt.Errorf("read stock migration: %w", err)
	}
	if _, err := db.ExecContext(ctx, "CREATE TABLE IF NOT EXISTS "+ownMySQLMarker+" (id int PRIMARY KEY) ENGINE=InnoDB;\n"+string(ddl)); err != nil {
		return fmt.Errorf("migrate %s in %s: %w", MySQLDatabase, o.Display(), err)
	}
	return nil
}

// PurgeOwnMySQL drops MySQLDatabase when it is ours. An absent one is nil; a foreign one is refused and kept.
func PurgeOwnMySQL(ctx context.Context, o OwnMySQL) error {
	d, err := ownMySQLOpen(ctx, o, "")
	if err != nil {
		return err
	}
	defer func() { _ = d.Close() }()
	f, err := inspectMySQL(ctx, d)
	if err != nil {
		return err
	}
	switch f.Schema {
	case SchemaAbsent:
		return nil
	case SchemaForeign:
		return foreignMySQLRefusal()
	}
	if _, err := d.ExecContext(ctx, "DROP DATABASE "+MySQLDatabase); err != nil {
		return fmt.Errorf("DROP DATABASE %s in %s: %w", MySQLDatabase, o.Display(), err)
	}
	return nil
}
