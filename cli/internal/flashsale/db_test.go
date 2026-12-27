package flashsale

import (
	"net/url"
	"strings"
	"testing"
)

func TestSuperDSN(t *testing.T) {
	got := SuperDSN("127.0.0.1:55001", "abc123")
	if got != "postgres://failcraft:abc123@127.0.0.1:55001/failcraft?sslmode=disable" { //nolint:gosec // test fixture, not a credential
		t.Fatalf("got %q", got)
	}
	u, err := url.Parse(SuperDSN("127.0.0.1:1", "p@ss/word"))
	if err != nil {
		t.Fatal(err)
	}
	if pw, _ := u.User.Password(); pw != "p@ss/word" || u.Host != "127.0.0.1:1" {
		t.Fatalf("password or host not preserved: %v", u)
	}
}

func TestMigrateRejectsNonHexPasswordBeforeConnecting(t *testing.T) {
	for _, pw := range []string{"", "x'; DROP ROLE y; --", "ABC", strings.Repeat("a", 129)} {
		if err := Migrate(t.Context(), "postgres://127.0.0.1:1/x", pw); err == nil || !strings.Contains(err.Error(), "hex") {
			t.Errorf("password %q: err = %v", pw, err)
		}
	}
}

func TestMigrateSQLEmbedded(t *testing.T) {
	for file, table := range map[string]string{"001_init.sql": "skus", "002_async.sql": "outbox"} {
		sql, err := migrations.ReadFile("migrations/" + file)
		if err != nil || !strings.Contains(string(sql), "CREATE TABLE IF NOT EXISTS "+table) {
			t.Fatalf("migration %s missing table %s: %v", file, table, err)
		}
	}
}
