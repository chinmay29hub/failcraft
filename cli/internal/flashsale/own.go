package flashsale

import (
	"context"
	"crypto/tls"
	"errors"
	"fmt"
	"net"
	"net/netip"
	"strconv"
	"strings"
	"time"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgconn"
)

// OwnSchema is the only schema Failcraft touches in an own instance ("failcraft_" + SimID).
const OwnSchema = "failcraft_flashsale"

// ErrOwnRefused is wrapped by every own-instance policy refusal; up maps it to exit 2.
var ErrOwnRefused = errors.New("refused")

// Lookup resolves a host name to its addresses.
type Lookup func(ctx context.Context, host string) ([]netip.Addr, error)

// SystemLookup resolves with the system resolver.
func SystemLookup(ctx context.Context, host string) ([]netip.Addr, error) {
	return net.DefaultResolver.LookupNetIP(ctx, "ip", host)
}

// OwnPostgres is a checked --postgres DSN: one TCP host whose every address is loopback or private.
type OwnPostgres struct {
	DSN                               string     // as given; saved in state
	Host                              string     // as typed, for display
	Addr                              netip.Addr // the checked address; the CLI and the containers both connect here
	Port                              uint16
	User, Password, Database, SSLMode string // Password may come from PGPASSWORD or ~/.pgpass (pgx)
	Loopback                          bool
}

// refusedError keeps the message exact while still wrapping ErrOwnRefused.
type refusedError struct{ msg string }

func (e refusedError) Error() string { return e.msg }
func (e refusedError) Unwrap() error { return ErrOwnRefused }
func refusef(format string, a ...any) error {
	return refusedError{"--postgres: " + fmt.Sprintf(format, a...)}
}

// ParseOwnPostgres parses dsn with pgx and applies the own-instance address policy (D3, P6b-5, P6b-6).
// No error it returns contains the password.
func ParseOwnPostgres(ctx context.Context, dsn string, lookup Lookup) (OwnPostgres, error) {
	c, err := pgconn.ParseConfig(dsn)
	if err != nil {
		// pgconn's ParseConfigError redacts the password from the connection string it quotes.
		return OwnPostgres{}, refusef("cannot parse the connection string: %s", err.Error())
	}
	// sslmode prefer/allow add a same-host fallback; a different host or port means several hosts.
	for _, fb := range c.Fallbacks {
		if fb.Host != c.Host || fb.Port != c.Port {
			return OwnPostgres{}, refusef("give exactly one host")
		}
	}
	if strings.HasPrefix(c.Host, "/") {
		return OwnPostgres{}, refusef("unix sockets cannot be reached from containers; use host=localhost")
	}
	mode := sslMode(c)
	if mode == "verify-ca" || mode == "verify-full" {
		return OwnPostgres{}, refusef("sslmode %s needs certificate files the containers do not have; use disable, allow, prefer or require", mode)
	}
	for _, p := range []string{"search_path", "options"} {
		for k := range c.RuntimeParams {
			if strings.EqualFold(k, p) {
				return OwnPostgres{}, refusef("remove %s from the connection string; Failcraft sets the search_path itself", p)
			}
		}
	}
	addr, err := checkHost(ctx, c.Host, lookup, "--postgres")
	if err != nil {
		return OwnPostgres{}, err
	}
	return OwnPostgres{
		DSN: dsn, Host: c.Host, Addr: addr, Port: c.Port,
		User: c.User, Password: c.Password, Database: c.Database, SSLMode: mode,
		Loopback: addr.IsLoopback(),
	}, nil
}

// checkHost resolves host (an IP literal is used as is) and requires every address to be loopback or
// private. It returns the first IPv4 address, else the first one.
func checkHost(ctx context.Context, host string, lookup Lookup, flag string) (netip.Addr, error) {
	var addrs []netip.Addr
	if a, err := netip.ParseAddr(host); err == nil {
		addrs = []netip.Addr{a}
	} else {
		addrs, err = lookup(ctx, host)
		if err != nil {
			return netip.Addr{}, fmt.Errorf("%s: cannot resolve host %s: %w", flag, host, err)
		}
		if len(addrs) == 0 {
			return netip.Addr{}, fmt.Errorf("%s: host %s has no addresses", flag, host)
		}
	}
	var pick netip.Addr
	for _, a := range addrs {
		a = a.Unmap()
		if !a.IsLoopback() && !a.IsPrivate() {
			return netip.Addr{}, refusedError{fmt.Sprintf("%s: host %s resolves to %s, which is not a loopback or private address (only local databases are allowed)", flag, host, a)}
		}
		if !pick.IsValid() || (!pick.Is4() && a.Is4()) {
			pick = a
		}
	}
	return pick.WithZone(""), nil
}

// sslMode recovers the effective sslmode from the TLS configs pgconn built (it does not keep the string).
func sslMode(c *pgconn.Config) string {
	var fb *tls.Config
	hasFallback := len(c.Fallbacks) > 0
	if hasFallback {
		fb = c.Fallbacks[0].TLSConfig
	}
	switch t := c.TLSConfig; {
	case t == nil && fb == nil:
		return "disable"
	case t == nil:
		return "allow"
	case hasFallback:
		return "prefer"
	case t.VerifyPeerCertificate != nil:
		return "verify-ca"
	case !t.InsecureSkipVerify:
		return "verify-full"
	default:
		return "require"
	}
}

// ContainerHost is the host the stack's containers dial.
func (o OwnPostgres) ContainerHost() string {
	if o.Loopback {
		return "host.docker.internal"
	}
	return o.Addr.String()
}

// Display is "user@host:port/db"; it never shows the password.
func (o OwnPostgres) Display() string {
	return o.User + "@" + net.JoinHostPort(o.Host, strconv.Itoa(int(o.Port))) + "/" + o.Database
}

// ConnConfig parses the DSN again, pins every host to the checked address (no second DNS lookup) and
// scopes the session to OwnSchema under application_name app.
func (o OwnPostgres) ConnConfig(app string) (*pgx.ConnConfig, error) {
	cfg, err := pgx.ParseConfig(o.DSN)
	if err != nil {
		return nil, refusef("cannot parse the connection string: %s", err.Error())
	}
	pinned := o.Addr.String()
	cfg.Host = pinned
	for _, fb := range cfg.Fallbacks {
		fb.Host = pinned
	}
	cfg.RuntimeParams["search_path"] = OwnSchema
	cfg.RuntimeParams["application_name"] = app
	return cfg, nil
}

// ownMarker is the comment that marks OwnSchema as created by Failcraft.
const ownMarker = "failcraft:flashsale"

// SchemaState says whether OwnSchema exists in the database, and who made it.
type SchemaState string

const (
	SchemaAbsent  SchemaState = "absent"
	SchemaOurs    SchemaState = "ours"    // exists and carries ownMarker
	SchemaForeign SchemaState = "foreign" // exists without ownMarker: never touched
)

// OwnFacts is what InspectOwn learns about an own instance.
type OwnFacts struct {
	User, Database, ServerVersion           string // ServerVersion = current_setting('server_version')
	VersionNum, MaxConnections, Connections int    // Connections sums pg_stat_database.numbackends: every role's sessions, this one included
	CanCreate                               bool   // has_database_privilege(current_database(), 'CREATE')
	Schema                                  SchemaState
}

// ownConnectTimeout bounds the first look at an own database, so an unreachable private address fails fast.
// A variable so tests can shorten it.
var ownConnectTimeout = 15 * time.Second

// InspectOwn connects to the own instance and reads its facts; it changes nothing.
func InspectOwn(ctx context.Context, o OwnPostgres) (OwnFacts, error) {
	ctx, cancel := context.WithTimeout(ctx, ownConnectTimeout)
	defer cancel()
	conn, err := dialOwn(ctx, o)
	if err != nil {
		return OwnFacts{}, err
	}
	defer func() { _ = conn.Close(context.WithoutCancel(ctx)) }()
	return inspectConn(ctx, conn)
}

func inspectConn(ctx context.Context, conn *pgx.Conn) (OwnFacts, error) {
	var f OwnFacts
	var schema *string
	err := conn.QueryRow(ctx, `SELECT current_user, current_database(), current_setting('server_version'),
  current_setting('server_version_num')::int, current_setting('max_connections')::int,
  (SELECT coalesce(sum(numbackends), 0) FROM pg_stat_database)::int,
  has_database_privilege(current_database(), 'CREATE'),
  (SELECT CASE WHEN obj_description(oid, 'pg_namespace') = $2 THEN 'ours' ELSE 'foreign' END
     FROM pg_namespace WHERE nspname = $1)`, OwnSchema, ownMarker).
		Scan(&f.User, &f.Database, &f.ServerVersion, &f.VersionNum, &f.MaxConnections, &f.Connections, &f.CanCreate, &schema)
	if err != nil {
		return OwnFacts{}, fmt.Errorf("inspect the own postgres: %w", err)
	}
	f.Schema = SchemaAbsent
	if schema != nil {
		f.Schema = SchemaState(*schema)
	}
	return f, nil
}

// Refusal is nil when Failcraft may use the instance, else an error wrapping ErrOwnRefused.
func (f OwnFacts) Refusal() error {
	switch {
	case f.VersionNum < 140000:
		return refusedError{fmt.Sprintf("PostgreSQL %s is too old: real mode needs 14 or newer", f.ServerVersion)}
	case f.Schema == SchemaForeign:
		return foreignRefusal(f.Database)
	case f.Schema == SchemaAbsent && !f.CanCreate:
		return refusedError{fmt.Sprintf("role %s cannot create schemas in database %s: run GRANT CREATE ON DATABASE %s TO %s",
			f.User, f.Database, f.Database, f.User)}
	}
	return nil
}

func foreignRefusal(db string) error {
	return refusedError{fmt.Sprintf("schema %s already exists in %s and was not created by Failcraft; drop or rename it, or use another database",
		OwnSchema, db)}
}

// errForeignCode is the SQLSTATE ownMigrateSQL raises when the schema turned foreign after the inspection.
const errForeignCode = "FC001"

// ownMigrateSQL creates and marks the schema unless it exists (so CREATE on the database is needed only the
// first time), refuses an unmarked one, then runs the stock migration in it (search_path is OwnSchema).
const ownMigrateSQL = `DO $$ BEGIN
  IF NOT EXISTS (SELECT FROM pg_namespace WHERE nspname = '` + OwnSchema + `') THEN
    CREATE SCHEMA ` + OwnSchema + `;
    COMMENT ON SCHEMA ` + OwnSchema + ` IS '` + ownMarker + `';
  ELSIF NOT EXISTS (SELECT FROM pg_namespace WHERE nspname = '` + OwnSchema + `'
                    AND obj_description(oid, 'pg_namespace') = '` + ownMarker + `') THEN
    RAISE EXCEPTION USING ERRCODE = '` + errForeignCode + `', MESSAGE = 'schema ` + OwnSchema + ` is not marked ` + ownMarker + `';
  END IF;
END $$;
`

// MigrateOwn creates OwnSchema (marked) and the stock tables in it, after the Refusal checks. It never
// creates a role and touches nothing outside the schema. Running it again is a no-op.
func MigrateOwn(ctx context.Context, o OwnPostgres) error {
	conn, err := dialOwn(ctx, o)
	if err != nil {
		return err
	}
	defer func() { _ = conn.Close(context.WithoutCancel(ctx)) }()
	f, err := inspectConn(ctx, conn)
	if err != nil {
		return err
	}
	if err := f.Refusal(); err != nil {
		return err
	}
	initSQL, err := migrations.ReadFile("migrations/001_init.sql")
	if err != nil {
		return fmt.Errorf("read stock migration: %w", err)
	}
	// No arguments: pgx sends one simple query, so the script runs in one transaction.
	if _, err := conn.Exec(ctx, ownMigrateSQL+string(initSQL)); err != nil {
		if pgErr, ok := errors.AsType[*pgconn.PgError](err); ok && pgErr.Code == errForeignCode {
			return foreignRefusal(f.Database)
		}
		return fmt.Errorf("migrate schema %s in %s: %w", OwnSchema, o.Display(), err)
	}
	return nil
}

// ConnectOwn opens the CLI's session (application_name failcraft-cli). It refuses unless OwnSchema exists,
// carries the marker and is the session's current_schema().
func ConnectOwn(ctx context.Context, o OwnPostgres) (*pgx.Conn, error) {
	conn, err := dialOwn(ctx, o)
	if err != nil {
		return nil, err
	}
	refuse := func(err error) (*pgx.Conn, error) {
		_ = conn.Close(context.WithoutCancel(ctx))
		return nil, err
	}
	f, err := inspectConn(ctx, conn)
	if err != nil {
		return refuse(err)
	}
	switch f.Schema {
	case SchemaAbsent:
		return refuse(refusedError{fmt.Sprintf("schema %s is missing in %s: run `failcraft up flashsale --postgres …` again",
			OwnSchema, f.Database)})
	case SchemaForeign:
		return refuse(foreignRefusal(f.Database))
	}
	var current *string
	if err := conn.QueryRow(ctx, "SELECT current_schema()").Scan(&current); err != nil {
		return refuse(fmt.Errorf("read current_schema(): %w", err))
	}
	if current == nil || *current != OwnSchema {
		return refuse(refusedError{fmt.Sprintf("the session's schema is not %s; check the role's search_path settings", OwnSchema)})
	}
	return conn, nil
}

// PurgeOwn drops OwnSchema and everything in it when it is ours. An absent schema is nil; a foreign one is
// refused and kept.
func PurgeOwn(ctx context.Context, o OwnPostgres) error {
	conn, err := dialOwn(ctx, o)
	if err != nil {
		return err
	}
	defer func() { _ = conn.Close(context.WithoutCancel(ctx)) }()
	f, err := inspectConn(ctx, conn)
	if err != nil {
		return err
	}
	switch f.Schema {
	case SchemaAbsent:
		return nil
	case SchemaForeign:
		return foreignRefusal(f.Database)
	}
	if err := DropSlot(ctx, conn); err != nil { // a leftover slot would retain WAL on the user's own server
		return err
	}
	if _, err := conn.Exec(ctx, "DROP SCHEMA "+OwnSchema+" CASCADE"); err != nil {
		return fmt.Errorf("DROP SCHEMA %s CASCADE in %s: %w", OwnSchema, o.Display(), err)
	}
	return nil
}

// dialOwn connects as failcraft-cli with the session scoped to OwnSchema. Errors show Display(), never the password.
func dialOwn(ctx context.Context, o OwnPostgres) (*pgx.Conn, error) {
	cfg, err := o.ConnConfig("failcraft-cli")
	if err != nil {
		return nil, err
	}
	conn, err := pgx.ConnectConfig(ctx, cfg)
	if err != nil {
		return nil, fmt.Errorf("connect to %s: %w", o.Display(), err)
	}
	return conn, nil
}
