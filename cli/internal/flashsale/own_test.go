package flashsale

import (
	"context"
	"errors"
	"fmt"
	"net/netip"
	"strings"
	"testing"
)

// isolatePGEnv keeps the developer's PG* variables, ~/.pgpass and ~/.postgresql out of the parse.
func isolatePGEnv(t *testing.T) {
	t.Helper()
	t.Setenv("HOME", t.TempDir())
	for _, k := range []string{"PGHOST", "PGPORT", "PGDATABASE", "PGUSER", "PGPASSWORD", "PGPASSFILE", "PGSSLMODE",
		"PGOPTIONS", "PGSERVICE", "PGSERVICEFILE", "PGAPPNAME", "PGSSLROOTCERT", "PGSSLCERT", "PGSSLKEY", "PGTARGETSESSIONATTRS"} {
		t.Setenv(k, "")
	}
}

// fakeLookup resolves from a map and fails for any other name, so no test touches the network.
func fakeLookup(m map[string][]string) Lookup {
	return func(_ context.Context, host string) ([]netip.Addr, error) {
		ss, ok := m[host]
		if !ok {
			return nil, fmt.Errorf("no such host %q", host)
		}
		out := make([]netip.Addr, len(ss))
		for i, s := range ss {
			out[i] = netip.MustParseAddr(s)
		}
		return out, nil
	}
}

var testHosts = map[string][]string{
	"localhost": {"127.0.0.1", "::1"},
	"db.lan":    {"192.168.1.9"},
	"mixed.lan": {"192.168.1.9", "8.8.8.8"},
	"v6first":   {"::1", "127.0.0.1"},
}

func TestParseOwnAcceptsLocal(t *testing.T) {
	isolatePGEnv(t)
	cases := []struct {
		dsn, host, addr, containerHost, db, sslmode string
		port                                        uint16
		loopback                                    bool
	}{
		{"postgres://u:pw@127.0.0.1:5432/dev", "127.0.0.1", "127.0.0.1", "host.docker.internal", "dev", "prefer", 5432, true},
		{"postgres://u@localhost/dev", "localhost", "127.0.0.1", "host.docker.internal", "dev", "prefer", 5432, true},
		{"host=10.1.2.3 user=u dbname=d", "10.1.2.3", "10.1.2.3", "10.1.2.3", "d", "prefer", 5432, false},
		{"postgres://u@[fd00::5]/d", "fd00::5", "fd00::5", "fd00::5", "d", "prefer", 5432, false},
		{"postgres://u@db.lan:6543/d?sslmode=disable", "db.lan", "192.168.1.9", "192.168.1.9", "d", "disable", 6543, false},
		{"postgres://u@127.0.0.1/d", "127.0.0.1", "127.0.0.1", "host.docker.internal", "d", "prefer", 5432, true}, // P6b-5
		{"postgres://u@v6first/d", "v6first", "127.0.0.1", "host.docker.internal", "d", "prefer", 5432, true},     // P6b-6
		{"host=::ffff:127.0.0.1 user=u dbname=d sslmode=allow", "::ffff:127.0.0.1", "127.0.0.1", "host.docker.internal", "d", "allow", 5432, true},
		{"postgres://u@172.16.0.4/d?sslmode=require&application_name=x", "172.16.0.4", "172.16.0.4", "172.16.0.4", "d", "require", 5432, false},
	}
	for _, c := range cases {
		t.Run(c.dsn, func(t *testing.T) {
			o, err := ParseOwnPostgres(context.Background(), c.dsn, fakeLookup(testHosts))
			if err != nil {
				t.Fatal(err)
			}
			if o.DSN != c.dsn || o.Host != c.host || o.Addr.String() != c.addr || o.ContainerHost() != c.containerHost ||
				o.Database != c.db || o.Port != c.port || o.Loopback != c.loopback || o.User != "u" || o.SSLMode != c.sslmode {
				t.Fatalf("got %+v (container host %q)", o, o.ContainerHost())
			}
		})
	}
}

func TestParseOwnPasswordFromEnv(t *testing.T) {
	isolatePGEnv(t)
	t.Setenv("PGPASSWORD", "envpw")
	o, err := ParseOwnPostgres(context.Background(), "postgres://u@127.0.0.1/d", fakeLookup(nil))
	if err != nil || o.Password != "envpw" {
		t.Fatalf("got %+v, %v", o, err)
	}
}

func TestParseOwnRefusesNonLocal(t *testing.T) {
	isolatePGEnv(t)
	nonLocal := func(host, addr string) string {
		return fmt.Sprintf("--postgres: host %s resolves to %s, which is not a loopback or private address (only local databases are allowed)", host, addr)
	}
	cases := []struct{ dsn, want string }{
		{"postgres://u@8.8.8.8/d", nonLocal("8.8.8.8", "8.8.8.8")},
		{"postgres://u@169.254.169.254/d", nonLocal("169.254.169.254", "169.254.169.254")},
		{"postgres://u@0.0.0.0/d", nonLocal("0.0.0.0", "0.0.0.0")},
		{"host=::ffff:8.8.8.8 user=u dbname=d", nonLocal("::ffff:8.8.8.8", "8.8.8.8")},
		{"postgres://u@100.64.0.1/d", nonLocal("100.64.0.1", "100.64.0.1")},
		{"postgres://u@224.0.0.1/d", nonLocal("224.0.0.1", "224.0.0.1")},
		{"host=fe80::1%lo0 user=u dbname=d", nonLocal("fe80::1%lo0", "fe80::1%lo0")},
		{"postgres://u@mixed.lan/d", nonLocal("mixed.lan", "8.8.8.8")},
		{"host=/var/run/postgresql user=u dbname=d", "--postgres: unix sockets cannot be reached from containers; use host=localhost"},
		{"host=a,b user=u dbname=d", "--postgres: give exactly one host"},
		{"host=127.0.0.1,127.0.0.2 user=u dbname=d", "--postgres: give exactly one host"}, // P6b-5
		{"postgres://u@127.0.0.1/d?sslmode=verify-full", "--postgres: sslmode verify-full needs certificate files the containers do not have; use disable, allow, prefer or require"},
		{"postgres://u@127.0.0.1/d?sslmode=verify-ca", "--postgres: sslmode verify-ca needs certificate files the containers do not have; use disable, allow, prefer or require"},
		{"postgres://u@127.0.0.1/d?search_path=x", "--postgres: remove search_path from the connection string; Failcraft sets the search_path itself"},
		{"postgres://u@127.0.0.1/d?options=-c%20search_path%3Dx", "--postgres: remove options from the connection string; Failcraft sets the search_path itself"},
	}
	for _, c := range cases {
		t.Run(c.dsn, func(t *testing.T) {
			_, err := ParseOwnPostgres(context.Background(), c.dsn, fakeLookup(testHosts))
			if !errors.Is(err, ErrOwnRefused) {
				t.Fatalf("err %v does not wrap ErrOwnRefused", err)
			}
			if err.Error() != c.want {
				t.Fatalf("got  %q\nwant %q", err, c.want)
			}
		})
	}
}

func TestParseOwnParseErrorRefused(t *testing.T) {
	isolatePGEnv(t)
	_, err := ParseOwnPostgres(context.Background(), "postgres://u:s3cretpw@127.0.0.1:notaport/d", fakeLookup(nil))
	if !errors.Is(err, ErrOwnRefused) || !strings.HasPrefix(err.Error(), "--postgres: cannot parse the connection string: ") {
		t.Fatalf("got %v", err)
	}
}

func TestParseOwnNeverEchoesPassword(t *testing.T) {
	isolatePGEnv(t)
	const pw = "s3cretpw"
	refused := []string{
		"postgres://u:" + pw + "@8.8.8.8/d",
		"postgres://u:" + pw + "@mixed.lan/d",
		"host=/var/run/postgresql user=u password=" + pw + " dbname=d",
		"host=a,b user=u password=" + pw + " dbname=d",
		"postgres://u:" + pw + "@127.0.0.1/d?sslmode=verify-full",
		"postgres://u:" + pw + "@127.0.0.1/d?search_path=x",
		"postgres://u:" + pw + "@127.0.0.1/d?options=-c%20search_path%3Dx",
		"postgres://u:" + pw + "@127.0.0.1:notaport/d",
		"postgres://u:" + pw + "@127.0.0.1/d?sslmode=bogus",
		"host=127.0.0.1 user=u password='" + pw + "' dbname=d sslmode=bogus",
		"host=127.0.0.1 user=u password=" + pw + " dbname=d port=x",
	}
	for _, dsn := range refused {
		_, err := ParseOwnPostgres(context.Background(), dsn, fakeLookup(testHosts))
		if !errors.Is(err, ErrOwnRefused) {
			t.Fatalf("%s: err %v does not wrap ErrOwnRefused", dsn, err)
		}
		if strings.Contains(err.Error(), pw) {
			t.Fatalf("error echoes the password: %v", err)
		}
	}
	o, err := ParseOwnPostgres(context.Background(), "postgres://u:"+pw+"@localhost/dev", fakeLookup(testHosts))
	if err != nil {
		t.Fatal(err)
	}
	if d := o.Display(); d != "u@localhost:5432/dev" || strings.Contains(d, pw) {
		t.Fatalf("Display() = %q", d)
	}
	o6, err := ParseOwnPostgres(context.Background(), "postgres://u:"+pw+"@[fd00::5]:6000/d", fakeLookup(nil))
	if err != nil || o6.Display() != "u@[fd00::5]:6000/d" {
		t.Fatalf("Display() = %q, %v", o6.Display(), err)
	}
}

func TestConnConfigPinsAndScopes(t *testing.T) {
	isolatePGEnv(t)
	o, err := ParseOwnPostgres(context.Background(), "postgres://u:pw@localhost/dev?application_name=mine", fakeLookup(testHosts))
	if err != nil {
		t.Fatal(err)
	}
	cfg, err := o.ConnConfig("failcraft-cli")
	if err != nil {
		t.Fatal(err)
	}
	if cfg.Host != "127.0.0.1" || cfg.Port != 5432 || cfg.Database != "dev" || cfg.User != "u" || cfg.Password != "pw" {
		t.Fatalf("got host %q port %d db %q user %q", cfg.Host, cfg.Port, cfg.Database, cfg.User)
	}
	if len(cfg.Fallbacks) == 0 {
		t.Fatal("default sslmode prefer should keep its plaintext fallback")
	}
	for _, fb := range cfg.Fallbacks {
		if fb.Host != "127.0.0.1" {
			t.Fatalf("fallback not pinned: %q", fb.Host)
		}
	}
	if cfg.RuntimeParams["search_path"] != OwnSchema || cfg.RuntimeParams["application_name"] != "failcraft-cli" {
		t.Fatalf("runtime params %v", cfg.RuntimeParams)
	}
	if OwnSchema != "failcraft_flashsale" {
		t.Fatalf("OwnSchema = %q", OwnSchema)
	}
}

func TestOwnFactsRefusal(t *testing.T) {
	ok := OwnFacts{User: "u", Database: "d", ServerVersion: "16.4", VersionNum: 160004, CanCreate: true, Schema: SchemaAbsent}
	cases := []struct {
		edit func(*OwnFacts)
		want string // "" = no refusal
	}{
		{func(*OwnFacts) {}, ""},
		{func(f *OwnFacts) { f.Schema = SchemaOurs; f.CanCreate = false }, ""},
		{func(f *OwnFacts) { f.ServerVersion, f.VersionNum = "13.9", 130009 }, "PostgreSQL 13.9 is too old: real mode needs 14 or newer"},
		{func(f *OwnFacts) { f.Schema = SchemaForeign },
			"schema failcraft_flashsale already exists in d and was not created by Failcraft; drop or rename it, or use another database"},
		{func(f *OwnFacts) { f.CanCreate = false }, "role u cannot create schemas in database d: run GRANT CREATE ON DATABASE d TO u"},
	}
	for i, c := range cases {
		f := ok
		c.edit(&f)
		err := f.Refusal()
		if c.want == "" {
			if err != nil {
				t.Errorf("case %d: %v", i, err)
			}
			continue
		}
		if !errors.Is(err, ErrOwnRefused) || err.Error() != c.want {
			t.Errorf("case %d: %v", i, err)
		}
	}
}
