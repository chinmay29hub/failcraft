package flashsale

import (
	"os"
	"regexp"
	"strings"
	"testing"
)

func TestRenderPatroniTopology(t *testing.T) {
	for _, repl := range []string{"async", "sync"} {
		o := renderOpts(t)
		o.Secrets.Etcd = strings.Repeat("3", 32)
		d := mustDesign(t, edit(t, presetRaw(t, 1), func(b, l []any) ([]any, []any) {
			for _, x := range b {
				if m := x.(map[string]any); m["kind"] == "postgres" {
					m["replication"] = map[string]any{"kind": repl, "replicas": 2, "lag": map[string]any{"kind": "constant", "ns": 0}}
				}
			}
			return b, l
		}))
		svcs, err := Services(d, o)
		if err != nil {
			t.Fatal(err)
		}
		for _, n := range []string{"pg-etcd-0", "pg-etcd-1", "pg-etcd-2", "pg-0", "pg-1", "pg-2", "pg"} {
			byName(t, svcs, n)
		}
		n0 := byName(t, svcs, "pg-0")
		if !n0.DevImage || n0.Image != "failcraft-patroni:dev" {
			t.Errorf("node image %q dev=%v", n0.Image, n0.DevImage)
		}
		want := `"synchronous_mode":` + map[string]string{"async": "false", "sync": "true"}[repl]
		if !strings.Contains(n0.Files[0].Content, want) {
			t.Errorf("%s: config lacks %s: %s", repl, want, n0.Files[0].Content)
		}
		if hp := byName(t, svcs, "pg"); !strings.Contains(hp.Files[0].Content, "server pg-2 pg-2:5432 check port 8008") || hp.DependsOn["pg-1"] != healthy {
			t.Errorf("haproxy %+v", hp)
		}
		if tp := byName(t, svcs, ToxiproxyService); !strings.Contains(tp.Files[0].Content, `"upstream":"pg:5000"`) {
			t.Errorf("toxiproxy %s", tp.Files[0].Content)
		}
		// replication crosses Toxiproxy: each node advertises its proxy, which forwards to the node's Postgres
		if !strings.Contains(n0.Files[0].Content, `"connect_address":"fc-toxiproxy:`) || n0.DependsOn[ToxiproxyService] != started {
			t.Errorf("%s: node does not advertise its replication proxy: %s", repl, n0.Files[0].Content)
		}
		for _, n := range []string{"pg-0", "pg-1", "pg-2"} {
			if tp := byName(t, svcs, ToxiproxyService); !strings.Contains(tp.Files[0].Content, `"name":"`+PatroniReplProxy(n)+`"`) ||
				!strings.Contains(tp.Files[0].Content, `"upstream":"`+n+`:5432"`) {
				t.Errorf("toxiproxy lacks the replication proxy of %s: %s", n, tp.Files[0].Content)
			}
		}
		if co := byName(t, svcs, "checkout-1"); co.DependsOn["pg"] != healthy {
			t.Errorf("checkout depends_on %v", co.DependsOn)
		}
	}
}

func TestPatroniDockerfilePinsBase(t *testing.T) {
	raw, err := os.ReadFile("patroni/Dockerfile")
	if err != nil {
		t.Fatal(err)
	}
	pg, _, _ := renderOpts(t).Images.Resolve("postgres")
	if from := regexp.MustCompile(`(?m)^FROM (\S+)`).FindStringSubmatch(string(raw)); from == nil || from[1] != pg {
		t.Errorf("FROM = %v, want %s", from, pg)
	}
	if !regexp.MustCompile(`(?m)^USER postgres$`).Match(raw) {
		t.Error("the image must end as USER postgres")
	}
}
