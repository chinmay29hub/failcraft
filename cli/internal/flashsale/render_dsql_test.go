package flashsale

import (
	"context"
	"encoding/json"
	"os"
	"strings"
	"testing"

	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

// dsqlPreset is preset 1 with its postgres box swapped for a distributed_sql box of the flavor.
func dsqlPreset(t *testing.T, flavor map[string]any, strategy string) json.RawMessage {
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
				box := map[string]any{"id": m["id"], "kind": "distributed_sql"}
				for k, v := range defaults["distributed_sql"] {
					box[k] = v
				}
				box["flavor"], box["strategy"] = flavor, map[string]any{"kind": strategy}
				boxes[i] = box
			}
		}
		return boxes, links
	})
}

func tidbFlavor() map[string]any {
	return map[string]any{"kind": "tidb", "tso_time": map[string]any{"kind": "exponential", "mean_ns": 500000}}
}

func dsqlServices(t *testing.T, flavor map[string]any) []stack.Service {
	t.Helper()
	d := mustDesign(t, dsqlPreset(t, flavor, "conditional_update"))
	if got := d.Unsupported(); len(got) != 0 {
		t.Fatalf("Unsupported() = %v", got)
	}
	svcs, err := Services(d, mysqlOpts(t))
	if err != nil {
		t.Fatal(err)
	}
	return svcs
}

func TestRenderTiDBThreeServices(t *testing.T) {
	svcs := dsqlServices(t, tidbFlavor())
	pg := byName(t, svcs, "pg")
	pd, kv := byName(t, svcs, "pg-pd"), byName(t, svcs, "pg-tikv")
	if kv.DependsOn["pg-pd"] != healthy || pg.DependsOn["pg-tikv"] != healthy || pd.DependsOn != nil {
		t.Errorf("chain: pd %v, tikv %v, tidb %v", pd.DependsOn, kv.DependsOn, pg.DependsOn)
	}
	if !strings.Contains(strings.Join(pg.Command, " "), "--path=pg-pd:2379") || pg.Ports[0] != 4000 {
		t.Errorf("tidb: %v %v", pg.Command, pg.Ports)
	}
	checkout := byName(t, svcs, "checkout-1")
	if !strings.Contains(checkout.Env["FAILCRAFT_CONFIG"], `"store_dialect":"mysql"`) || !strings.HasPrefix(checkout.Env["FAILCRAFT_DSN"], "mysql://failcraft_app:") {
		t.Errorf("checkout: %v", checkout.Env)
	}
	if !strings.Contains(byName(t, svcs, toxiproxyName).Files[0].Content, `"pg:4000"`) {
		t.Errorf("proxy upstream: %s", byName(t, svcs, toxiproxyName).Files[0].Content)
	}
}

func TestRenderVitessIsAmd64AndOptIn(t *testing.T) {
	svcs := dsqlServices(t, map[string]any{"kind": "vitess"})
	v := byName(t, svcs, "pg")
	if v.Platform != "linux/amd64" || v.Ports[0] != 33577 || !strings.Contains(strings.Join(v.Command, " "), "--keyspaces="+MySQLDatabase) {
		t.Errorf("vitess: %+v", v)
	}
	tbl := renderOpts(t).Images
	if im, ok := tbl["vitess"]; !ok || im.OptIn == "" || tbl.HasPlatform("vitess", "linux/arm64") {
		t.Errorf("images.json must mark vitess opt-in and amd64 only: %+v", im)
	}
}

func TestRenderYugabyteEnablesReadCommitted(t *testing.T) {
	svcs := dsqlServices(t, map[string]any{"kind": "yugabyte", "read_committed_enabled": true})
	y := byName(t, svcs, "pg")
	if !strings.Contains(strings.Join(y.Command, " "), "yb_enable_read_committed_isolation=true") || y.Ports[0] != 5433 {
		t.Errorf("yugabyte: %v %v", y.Command, y.Ports)
	}
	if strings.Contains(byName(t, svcs, "checkout-1").Env["FAILCRAFT_CONFIG"], "store_dialect") {
		t.Error("yugabyte must use the pg dialect")
	}
	if !strings.Contains(byName(t, svcs, toxiproxyName).Files[0].Content, `"pg:5433"`) {
		t.Error("proxy upstream is not 5433")
	}
}

func TestRenderCockroachSingleNode(t *testing.T) {
	svcs := dsqlServices(t, map[string]any{"kind": "cockroachdb"})
	c := byName(t, svcs, "pg")
	if c.Command[0] != "start-single-node" || c.Ports[0] != 26258 || !strings.Contains(strings.Join(c.Command, " "), "--insecure") {
		t.Errorf("cockroach: %v %v", c.Command, c.Ports)
	}
	if im := renderOpts(t).Images["cockroachdb"]; im.OptIn == "" {
		t.Error("cockroachdb must be opt-in")
	}
}

func TestDistributedSQLStrategiesOutsideTheVerifiedFourStaySimulated(t *testing.T) {
	d := mustDesign(t, dsqlPreset(t, tidbFlavor(), "group_commit"))
	if got := d.Unsupported(); len(got) != 1 || !strings.Contains(got[0], "group_commit runs on tidb in simulation only") {
		t.Errorf("Unsupported() = %v", got)
	}
}

func poolerPreset(t *testing.T, pinProb float64) json.RawMessage {
	t.Helper()
	return edit(t, mysqlPreset(t, "conditional_update"), func(boxes, links []any) ([]any, []any) {
		boxes = append(boxes, map[string]any{"id": "pool", "kind": "connection_pooler", "flavor": "proxysql", "mode": "transaction",
			"pool_size": 5, "max_client_conn": 32, "pin_prob": pinProb})
		for _, item := range links {
			if l := item.(map[string]any); l["from"] == "checkout" && l["role"] == storeRole {
				l["to"] = "pool"
			}
		}
		return boxes, append(links, map[string]any{"from": "pool", "to": "pg", "role": upstreamRole})
	})
}

func TestRenderProxySQLPoolsMySQLFamily(t *testing.T) {
	d := mustDesign(t, poolerPreset(t, 0.25))
	if got := d.Unsupported(); len(got) != 0 {
		t.Fatalf("Unsupported() = %v", got)
	}
	svcs, err := Services(d, mysqlOpts(t))
	if err != nil {
		t.Fatal(err)
	}
	p := byName(t, svcs, "pool")
	conf := p.Files[0].Content
	for _, want := range []string{`mysql_servers=`, `hostgroup=0 max_connections=5`, `username="failcraft_app"`, `max_connections=32`, "multiplexing=true", `admin_credentials="admin:admin;radmin:`, `interfaces="0.0.0.0:6033"`} {
		if !strings.Contains(conf, want) {
			t.Errorf("proxysql.cnf lacks %q:\n%s", want, conf)
		}
	}
	if !strings.Contains(conf, `address="fc-toxiproxy"`) || p.DependsOn["pg"] != healthy {
		t.Errorf("upstream: %s %v", conf, p.DependsOn)
	}
	checkout := byName(t, svcs, "checkout-1")
	cfg := checkout.Env["FAILCRAFT_CONFIG"]
	if !strings.Contains(cfg, `"store_dialect":"mysql"`) || !strings.Contains(cfg, `"pinned_share":0.25`) || strings.Contains(cfg, `"kind":"postgres"`) {
		t.Errorf("checkout config: %s", cfg)
	}
	if !strings.Contains(byName(t, svcs, toxiproxyName).Files[0].Content, `"pool:6033"`) {
		t.Error("the checkout's proxy does not point at proxysql:6033")
	}
}

func TestProxySQLPollerMapsConnUsed(t *testing.T) {
	p := &ProxySQLPoller{Box: "pool", ConnUsed: func(context.Context) ([]int64, error) { return []int64{3, 4}, nil }}
	got, err := p.Gauges(t.Context())
	if err != nil || got[MetricID("backend_connections", "box", "pool")] != 7 {
		t.Errorf("got %v, %v", got, err)
	}
}

func TestStoreAdminDSNPerTech(t *testing.T) {
	cases := map[string]string{
		"yugabyte":    "postgres://yugabyte:yugabyte@h:1/failcraft?sslmode=disable",
		"cockroachdb": "postgres://root@h:1/failcraft?sslmode=disable",
	}
	for tech, want := range cases {
		b := Box{ID: "pg", Kind: "distributed_sql", Raw: json.RawMessage(`{"flavor":{"kind":"` + tech + `"}}`)}
		if got := StoreAdminDSN(b, "h:1", stack.Secrets{}); got != want {
			t.Errorf("%s: %s", tech, got)
		}
	}
	if got := StoreRootDSN(Box{Kind: "distributed_sql"}, "h:1", stack.Secrets{MySQLRoot: "x"}); strings.Contains(got, ":x@") {
		t.Errorf("TiDB/Vitess root has no password: %s", got)
	}
}

func TestCockroachDDLUnwrapsGrantsAndUsesSequences(t *testing.T) {
	in, err := migrations.ReadFile("migrations/001_init.sql")
	if err != nil {
		t.Fatal(err)
	}
	out := cockroachDDL(string(in))
	if strings.Contains(out, "DO $$") || !strings.Contains(out, "serial_normalization = sql_sequence") || !strings.Contains(out, "ON SEQUENCE orders_id_seq") || !strings.Contains(out, "GRANT SELECT, INSERT, UPDATE, DELETE ON skus, orders, idempotency_keys TO failcraft_app;") {
		t.Errorf("rewritten migration:\n%s", out)
	}
}
