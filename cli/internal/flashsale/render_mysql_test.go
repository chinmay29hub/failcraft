package flashsale

import (
	"encoding/json"
	"os"
	"reflect"
	"strings"
	"testing"

	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

// mysqlPreset is preset 1 with its postgres box swapped for the MySQL defaults (isolation repeatable_read).
func mysqlPreset(t *testing.T, strategy string) json.RawMessage {
	t.Helper()
	raw, err := os.ReadFile("../../../testdata/flashsale/box-defaults.json")
	if err != nil {
		t.Fatal(err)
	}
	var defaults map[string]map[string]any
	if err := json.Unmarshal(raw, &defaults); err != nil {
		t.Fatal(err)
	}
	return edit(t, presetRaw(t, 1), func(boxes, links []any) ([]any, []any) {
		for i, b := range boxes {
			if m := b.(map[string]any); m["kind"] == "postgres" {
				box := map[string]any{"id": m["id"], "kind": "mysql"}
				for k, v := range defaults["mysql"] {
					box[k] = v
				}
				box["strategy"] = map[string]any{"kind": strategy}
				boxes[i] = box
			}
		}
		return boxes, links
	})
}

func mysqlOpts(t *testing.T) RenderOptions {
	o := renderOpts(t)
	o.Secrets.MySQLRoot, o.Secrets.MySQLApp = strings.Repeat("1", 32), strings.Repeat("2", 32)
	return o
}

func TestRenderMySQL(t *testing.T) {
	d := mustDesign(t, mysqlPreset(t, "naive_rmw"))
	if got := d.Unsupported(); len(got) != 0 {
		t.Fatalf("Unsupported() = %v", got)
	}
	svcs, err := Services(d, mysqlOpts(t))
	if err != nil {
		t.Fatal(err)
	}
	my := byName(t, svcs, "pg")
	tbl := mysqlOpts(t).Images
	if want, _, _ := tbl.Resolve("mysql"); my.Image != want {
		t.Errorf("image = %q, want the pinned mysql %q", my.Image, want)
	}
	if want := []string{"mysqld", "--max-connections=154", "--innodb-deadlock-detect=ON", "--innodb-lock-wait-timeout=50"}; !reflect.DeepEqual(my.Command, want) {
		t.Errorf("command = %v, want %v", my.Command, want)
	}
	if my.Health == nil || !strings.Contains(strings.Join(my.Health.Test, " "), "mysqladmin ping -h 127.0.0.1") {
		t.Errorf("health = %+v", my.Health)
	}
	if !reflect.DeepEqual(my.Volumes, []stack.Volume{{Name: "pg-data", Target: "/var/lib/mysql"}}) || !reflect.DeepEqual(my.Ports, []int{3306}) {
		t.Errorf("volumes %v ports %v", my.Volumes, my.Ports)
	}
	if my.Env["MYSQL_ROOT_PASSWORD"] != strings.Repeat("1", 32) {
		t.Errorf("env = %v", my.Env)
	}
	// The fault proxy fronts MySQL's port, and checkout speaks the mysql dialect to it.
	tp := byName(t, svcs, ToxiproxyService)
	if !strings.Contains(strings.Join(tp.Command, " ")+tp.Files[0].Content, "pg:3306") {
		t.Errorf("toxiproxy does not point at pg:3306: %v %v", tp.Command, tp.Files)
	}
	co := byName(t, svcs, "checkout-1")
	if !strings.Contains(co.Env["FAILCRAFT_CONFIG"], `"store_dialect":"mysql"`) {
		t.Errorf("config = %s", co.Env["FAILCRAFT_CONFIG"])
	}
	if dsn := co.Env["FAILCRAFT_DSN"]; !strings.HasPrefix(dsn, "mysql://failcraft_app:"+strings.Repeat("2", 32)+"@fc-toxiproxy:") || !strings.HasSuffix(dsn, "/failcraft_flashsale") {
		t.Errorf("dsn = %q", dsn)
	}
	if co.DependsOn["pg"] != healthy {
		t.Errorf("depends_on = %v", co.DependsOn)
	}
}

func TestMySQLUnsupportedStrategyAndOneBox(t *testing.T) {
	got := strings.Join(mustDesign(t, mysqlPreset(t, "group_commit")).Unsupported(), "\n")
	if !strings.Contains(got, "strategy group_commit runs on MySQL in simulation only") {
		t.Errorf("Unsupported() = %q", got)
	}
}
