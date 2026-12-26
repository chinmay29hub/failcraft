package render

import (
	"strings"
	"testing"

	"k8s.io/apimachinery/pkg/apis/meta/v1/unstructured"

	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
)

func TestP9ServicesRenderOnKubernetes(t *testing.T) {
	brokers := map[string]map[string]any{
		"kafka":         {"kind": "kafka", "partitions": 6, "key": "sku", "rebalance": "classic", "rebalance_ms": 3000, "commit": "after_process", "consumer": "group"},
		"nats":          {"kind": "nats", "ack_wait_ms": 2000, "max_deliver": 3, "max_ack_pending": 10},
		"redis_streams": {"kind": "redis_streams", "autoclaim_idle_ms": 500, "autoclaim_interval_ms": 100},
	}
	cases := map[string]func(d map[string]any){
		"redis": func(d map[string]any) { box(d, "kv")["flavor"] = "redis" },
	}
	for name, b := range brokers {
		cases[name] = func(d map[string]any) { box(d, "orders")["broker"] = b }
	}
	for name, edit := range cases {
		t.Run(name, func(t *testing.T) {
			d := preset(t, "8")
			edit(d)
			y, err := YAML(mustRender(t, d))
			if err != nil {
				t.Fatal(err)
			}
			for _, l := range strings.Split(string(y), "\n") {
				if img, ok := strings.CutPrefix(strings.TrimSpace(l), "image: "); ok && !strings.Contains(img, "@sha256:") && !strings.HasPrefix(img, "failcraft-services:") {
					t.Errorf("image %s is not a digest", img)
				}
			}
			if strings.Contains(string(y), "hostPath") {
				t.Error("hostPath volume")
			}
		})
	}
}

func TestP9DockerOnlyRefusedOnKubernetes(t *testing.T) {
	d := preset(t, "4")
	box(d, "lb")["tech"] = "haproxy"
	box(d, "lb")["algorithm"] = "round_robin"
	if _, err := render(t, d); err == nil || !strings.Contains(err.Error(), "runs on Docker only for now") {
		t.Fatalf("err = %v", err)
	}
}

func TestTraefikGatewayRoute(t *testing.T) {
	g := flashsale.GatewaySpec{ID: "gw", Backend: "checkout", TimeoutMS: 2000}
	g.Retry.Retries, g.Retry.Backoff.Kind = 2, "none"
	ms, err := GatewayTraefik(ns, g)
	if err != nil {
		t.Fatal(err)
	}
	route := find[map[string]any](t, ms, "HTTPRoute", "gw")
	refs, _, _ := unstructured.NestedSlice(route, "spec", "parentRefs")
	if len(refs) != 1 || refs[0].(map[string]any)["name"] != "failcraft-traefik" {
		t.Fatalf("parentRefs = %v", refs)
	}
	rules, _, _ := unstructured.NestedSlice(route, "spec", "rules")
	if _, ok := rules[0].(map[string]any)["retry"]; !ok {
		t.Fatal("retries from the gateway box are missing")
	}
	if class := find[map[string]any](t, ms, "GatewayClass", "traefik"); class == nil {
		t.Fatal("no traefik GatewayClass")
	}
}
