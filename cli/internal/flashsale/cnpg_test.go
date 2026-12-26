package flashsale

import (
	"strings"
	"testing"

	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

// replicated is preset 1 with two read replicas on its postgres box.
func replicated(t *testing.T) (Design, RenderOptions) {
	t.Helper()
	raw := edit(t, presetRaw(t, 1), func(b, l []any) ([]any, []any) {
		for _, x := range b {
			if m := x.(map[string]any); m["kind"] == "postgres" {
				m["replication"] = map[string]any{"kind": "async", "replicas": 2, "lag": map[string]any{"kind": "constant", "ns": 0}}
			}
		}
		return b, l
	})
	o := renderOpts(t)
	o.Target, o.Namespace = "k8s", "failcraft-flashsale"
	return mustDesign(t, raw), o
}

func TestCNPGService(t *testing.T) {
	d, o := replicated(t)
	svcs, err := Services(d, o)
	if err != nil {
		t.Fatal(err)
	}
	var pg *stack.Service
	for i, s := range svcs {
		if s.Kind == "postgres" {
			pg = &svcs[i]
		}
	}
	if pg == nil || pg.CNPG == nil || pg.CNPG.Instances != 3 || pg.Image != o.Images["cnpg-postgres"].Ref || pg.Stateful {
		t.Fatalf("postgres service %+v", pg)
	}
	if !strings.Contains(pg.CNPG.InitSQL, "PASSWORD '"+testSecrets.PGSuper+"'") || !strings.Contains(pg.CNPG.InitSQL, "CREATE DATABASE failcraft OWNER failcraft") {
		t.Fatalf("init SQL %q", pg.CNPG.InitSQL)
	}
	if got := AddonsFor(d); !strings.Contains(strings.Join(got, ","), "cloudnative-pg") {
		t.Fatalf("add-ons %v", got)
	}
	for _, s := range svcs {
		if s.Kind != "toxiproxy" {
			continue
		}
		if conf := s.Files[0].Content; !strings.Contains(conf, `"upstream":"pg-rw:5432"`) {
			t.Fatalf("toxiproxy config %s", conf)
		}
	}
	if msgs := d.UnsupportedFor("k8s"); len(msgs) != 0 {
		t.Fatalf("unsupported on k8s: %v", msgs)
	}
	if msgs := d.UnsupportedFor("docker"); len(msgs) != 0 { // Patroni
		t.Fatalf("unsupported on docker: %v", msgs)
	}
}

func TestCNPGInitSecretIsHexOnly(t *testing.T) {
	d, o := replicated(t)
	o.Secrets.PGSuper = "x'; DROP"
	if _, err := Services(d, o); err == nil || !strings.Contains(err.Error(), "hex") {
		t.Fatalf("err = %v", err)
	}
}
