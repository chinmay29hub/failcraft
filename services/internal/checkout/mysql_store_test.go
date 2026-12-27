package checkout

import (
	"context"
	"database/sql/driver"
	"encoding/json"
	"errors"
	"os"
	"strings"
	"testing"

	"github.com/go-sql-driver/mysql"
)

func TestMySQLDSN(t *testing.T) {
	got, err := MySQLDSN("mysql://failcraft_app:s3cret@mysql-box:3306/failcraft_flashsale")
	if err != nil {
		t.Fatal(err)
	}
	for _, want := range []string{"failcraft_app:s3cret@tcp(mysql-box:3306)/failcraft_flashsale?", "parseTime=true", "time_zone=%27%2B00%3A00%27"} {
		if !strings.Contains(got, want) {
			t.Errorf("DSN %q lacks %q", got, want)
		}
	}
	if _, err := MySQLDSN("postgres://u:p@h/db"); err == nil {
		t.Error("a postgres URL was accepted as a MySQL DSN")
	}
}

func TestCodeOfMySQL(t *testing.T) {
	for n, want := range map[uint16]string{1213: "deadlock", 1205: "lock_wait_timeout", 1062: "unique_violation", 1040: "too_many_clients", 9999: "internal"} {
		if got := codeOf(&mysql.MySQLError{Number: n}); got != want {
			t.Errorf("MySQL error %d -> %q, want %q", n, got, want)
		}
	}
}

func TestMySQLDialectConfig(t *testing.T) {
	raw, err := os.ReadFile("../../../testdata/real/checkout-config.json")
	if err != nil {
		t.Fatal(err)
	}
	var m map[string]any
	if err := json.Unmarshal(raw, &m); err != nil {
		t.Fatal(err)
	}
	m["store_dialect"] = "mysql"
	with := func(strategy string) error {
		m["store"].(map[string]any)["strategy"] = map[string]any{"kind": strategy}
		b, _ := json.Marshal(m)
		_, err := LoadConfig(b)
		return err
	}
	for _, kind := range []string{"naive_rmw", "select_for_update", "conditional_update"} {
		if err := with(kind); err != nil {
			t.Errorf("%s on mysql: %v", kind, err)
		}
	}
	if err := with("group_commit"); err == nil {
		t.Error("group_commit on mysql was accepted")
	}
	m["store_dialect"] = "oracle"
	if err := with("naive_rmw"); err == nil || !strings.Contains(err.Error(), "store_dialect") {
		t.Errorf("unknown dialect error = %v", err)
	}
}

func TestPinnedShareValidationAndConnector(t *testing.T) {
	raw, err := os.ReadFile("../../../testdata/real/checkout-config.json")
	if err != nil {
		t.Fatal(err)
	}
	var m map[string]any
	if err := json.Unmarshal(raw, &m); err != nil {
		t.Fatal(err)
	}
	load := func(dialect string, share float64) error {
		m["store_dialect"], m["pinned_share"] = dialect, share
		m["store"].(map[string]any)["strategy"] = map[string]any{"kind": "naive_rmw"}
		b, _ := json.Marshal(m)
		_, err := LoadConfig(b)
		return err
	}
	if err := load("mysql", 0.5); err != nil {
		t.Errorf("0.5 on mysql: %v", err)
	}
	for _, c := range []struct {
		dialect string
		share   float64
	}{{"mysql", 1.5}, {"mysql", -0.1}, {"pg", 0.5}} {
		if err := load(c.dialect, c.share); err == nil {
			t.Errorf("%+v was accepted", c)
		}
	}
	for share, want := range map[float64]int{0: 0, 1: 20} {
		var n int
		pc := pinningConnector{fakeConnector{&n}, share}
		for range 20 {
			if _, err := pc.Connect(t.Context()); err != nil {
				t.Fatal(err)
			}
		}
		if n != want {
			t.Errorf("share %v pinned %d of 20, want %d", share, n, want)
		}
	}
}

type fakeConnector struct{ pinned *int }

func (f fakeConnector) Connect(context.Context) (driver.Conn, error) { return fakeConn{f.pinned}, nil }
func (fakeConnector) Driver() driver.Driver                          { return nil }

type fakeConn struct{ pinned *int }

func (fakeConn) Prepare(string) (driver.Stmt, error) { return nil, errors.New("unused") }
func (fakeConn) Close() error                        { return nil }
func (fakeConn) Begin() (driver.Tx, error)           { return nil, errors.New("unused") }
func (c fakeConn) ExecContext(_ context.Context, q string, _ []driver.NamedValue) (driver.Result, error) {
	if q == "SET @failcraft_pin = 1" {
		*c.pinned++
	}
	return nil, nil
}
