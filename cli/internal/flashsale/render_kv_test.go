package flashsale

import (
	"reflect"
	"slices"
	"strings"
	"testing"
)

// kvDesign is preset 8 cut down to buyers, lb, checkout, kv and pg, with the KV box edited by f.
func kvDesign(t *testing.T, f func(kv map[string]any)) Design {
	t.Helper()
	keep := []string{"buyers", "lb", "checkout", "kv", "pg"}
	raw := edit(t, presetRaw(t, 8), func(b, l []any) ([]any, []any) {
		var boxes, links []any
		for _, x := range b {
			if m := x.(map[string]any); slices.Contains(keep, m["id"].(string)) {
				boxes = append(boxes, m)
				if m["id"] == "kv" {
					f(m)
				}
			}
		}
		for _, x := range l {
			if m := x.(map[string]any); slices.Contains(keep, m["from"].(string)) && slices.Contains(keep, m["to"].(string)) {
				links = append(links, m)
			}
		}
		return boxes, links
	})
	return mustDesign(t, raw)
}

func TestRenderRedisUsesRedisImage(t *testing.T) {
	o := renderOpts(t)
	d := kvDesign(t, func(kv map[string]any) { kv["flavor"] = "redis" })
	if got := d.Unsupported(); len(got) != 0 {
		t.Fatalf("Unsupported() = %v", got)
	}
	svcs, err := Services(d, o)
	if err != nil {
		t.Fatal(err)
	}
	want, _, _ := o.Images.Resolve("redis")
	for _, n := range []string{"kv", "kv-r0"} {
		s := byName(t, svcs, n)
		if s.Image != want || !strings.Contains(strings.Join(s.Command, " "), "redis-server") || strings.Contains(strings.Join(s.Command, " "), "valkey") {
			t.Errorf("%s: image %q command %v", n, s.Image, s.Command)
		}
		if s.Health.Test[1] != "redis-cli" {
			t.Errorf("%s: health %v", n, s.Health.Test)
		}
	}
}

func TestRenderMemcachedCheckout(t *testing.T) {
	o := renderOpts(t)
	d := kvDesign(t, func(kv map[string]any) {
		kv["flavor"] = "memcached"
		kv["strategy"] = map[string]any{"kind": "kv_decr"}
		delete(kv, "replication")
	})
	if got := d.Unsupported(); len(got) != 0 {
		t.Fatalf("Unsupported() = %v", got)
	}
	svcs, err := Services(d, o)
	if err != nil {
		t.Fatal(err)
	}
	mc := byName(t, svcs, "kv")
	if want, _, _ := o.Images.Resolve("memcached"); mc.Image != want || !reflect.DeepEqual(mc.Ports, []int{11211}) || mc.Command[0] != "memcached" {
		t.Errorf("memcached service %+v", mc)
	}
	co := byName(t, svcs, "checkout-1")
	cfg := co.Env["FAILCRAFT_CONFIG"]
	if !strings.Contains(cfg, `"store_dialect":"memcached"`) || !strings.Contains(cfg, `"kind":"cache_kv"`) || !strings.HasPrefix(co.Env["FAILCRAFT_MEMCACHED"], "fc-toxiproxy:") {
		t.Errorf("checkout env %v", co.Env)
	}
	if tp := byName(t, svcs, ToxiproxyService); !strings.Contains(tp.Files[0].Content, `"upstream":"kv:11211"`) {
		t.Errorf("toxiproxy %s", tp.Files[0].Content)
	}
}

func TestRenderDynamoDBLocal(t *testing.T) {
	o := renderOpts(t)
	d := kvDesign(t, func(kv map[string]any) {
		kv["kind"] = "nosql"
		kv["tech"] = "dynamodb"
		kv["strategy"] = map[string]any{"kind": "conditional_update"}
		for _, k := range []string{"flavor", "cmd_time", "script_time", "replication"} {
			delete(kv, k)
		}
	})
	svcs, err := Services(d, o)
	if err != nil {
		t.Fatal(err)
	}
	ddb := byName(t, svcs, "kv")
	if want, _, _ := o.Images.Resolve("dynamodb-local"); ddb.Image != want || !reflect.DeepEqual(ddb.Ports, []int{8000}) {
		t.Errorf("dynamodb service %+v", ddb)
	}
	co := byName(t, svcs, "checkout-1")
	if !strings.Contains(co.Env["FAILCRAFT_CONFIG"], `"store_dialect":"dynamodb"`) || !strings.HasPrefix(co.Env["FAILCRAFT_DYNAMODB"], "http://fc-toxiproxy:") {
		t.Errorf("checkout env %v", co.Env)
	}
}
