package flashsale

import (
	"strings"
	"testing"
)

func TestParseOwnMySQL(t *testing.T) {
	lk := fakeLookup(testHosts)
	o, err := ParseOwnMySQL(t.Context(), "root:s3cret@tcp(localhost:3307)/other", lk)
	if err != nil || !o.Loopback || o.Port != 3307 || o.ContainerHost() != "host.docker.internal" || o.User != "root" {
		t.Fatalf("got %+v, %v", o, err)
	}
	if strings.Contains(o.Display(), "s3cret") {
		t.Error("Display shows the password")
	}
	if d := o.ClientDSN(); !strings.Contains(d, "/"+MySQLDatabase+"?") || !strings.Contains(d, "127.0.0.1:3307") {
		t.Errorf("ClientDSN %q", d)
	}
	for dsn, want := range map[string]string{
		"u:p@tcp(8.8.8.8:3306)/":     "not a loopback or private",
		"u:p@tcp(mixed.lan:3306)/":   "not a loopback or private",
		"u:p@unix(/tmp/my.sock)/":    "only tcp",
		"u:p@tcp(nohost.example:1)/": "cannot resolve",
		"not a dsn":                  "cannot parse",
	} {
		_, err := ParseOwnMySQL(t.Context(), dsn, lk)
		if err == nil || !strings.Contains(err.Error(), want) || strings.Contains(err.Error(), ":p@") {
			t.Errorf("%s: err = %v, want %q", dsn, err, want)
		}
	}
	if _, err := ParseOwnMySQL(t.Context(), "u:p@tcp(8.8.8.8:3306)/", lk); !strings.HasPrefix(err.Error(), "--mysql:") {
		t.Errorf("message %q", err)
	}
}

func TestOwnMySQLFactsRefusal(t *testing.T) {
	for _, c := range []struct {
		f    OwnMySQLFacts
		want string
	}{
		{OwnMySQLFacts{ServerVersion: "8.4.3", Schema: SchemaAbsent}, ""},
		{OwnMySQLFacts{ServerVersion: "9.1.0", Schema: SchemaOurs}, ""},
		{OwnMySQLFacts{ServerVersion: "5.7.44"}, "8.0.16"},
		{OwnMySQLFacts{ServerVersion: "8.0.12"}, "8.0.16"},
		{OwnMySQLFacts{ServerVersion: "11.4.2-MariaDB"}, "8.0.16"},
		{OwnMySQLFacts{ServerVersion: "8.4.3", Schema: SchemaForeign}, "not created by Failcraft"},
	} {
		err := c.f.Refusal()
		if (c.want == "") != (err == nil) || (err != nil && (!strings.Contains(err.Error(), c.want) || !errorsIsOwn(err))) {
			t.Errorf("%+v: %v, want %q", c.f, err, c.want)
		}
	}
}

func errorsIsOwn(err error) bool { _, ok := err.(refusedError); return ok }

func TestRenderOwnMySQLHasNoContainerAndPointsProxyAtIt(t *testing.T) {
	d := mustDesign(t, mysqlPreset(t, "conditional_update"))
	o := mysqlOpts(t)
	own, err := ParseOwnMySQL(t.Context(), "me:pw@tcp(127.0.0.1:3306)/", fakeLookup(testHosts))
	if err != nil {
		t.Fatal(err)
	}
	o.OwnMySQL = &own
	svcs, err := Services(d, o)
	if err != nil {
		t.Fatal(err)
	}
	var toxi, checkout string
	for _, s := range svcs {
		if s.Kind == "mysql" {
			t.Errorf("a mysql container was rendered: %s", s.Name)
		}
		if s.Name == toxiproxyName {
			toxi = strings.Join(s.ExtraHosts, ",") + string(s.Files[0].Content)
		}
		if s.Kind == "checkout" {
			checkout = s.Env["FAILCRAFT_DSN"]
			if _, dep := s.DependsOn[StoreBoxID(d)]; dep {
				t.Error("checkout waits for a store container that does not exist")
			}
		}
	}
	if !strings.Contains(toxi, "host.docker.internal:host-gateway") || !strings.Contains(toxi, "host.docker.internal:3306") {
		t.Errorf("toxiproxy: %s", toxi)
	}
	if !strings.HasPrefix(checkout, "mysql://me:pw@fc-toxiproxy:") || !strings.HasSuffix(checkout, "/"+MySQLDatabase) {
		t.Errorf("checkout DSN %q", checkout)
	}
}
