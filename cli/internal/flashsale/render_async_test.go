package flashsale

import (
	"bytes"
	"encoding/json"
	"net"
	"net/url"
	"os"
	"strings"
	"testing"

	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

func TestRenderPreset06Golden(t *testing.T) {
	renderAsyncGolden(t, 6, "testdata/compose-preset06.golden.json")
}
func TestRenderPreset08Golden(t *testing.T) {
	renderAsyncGolden(t, 8, "testdata/compose-preset08.golden.json")
}

func renderAsyncGolden(t *testing.T, preset int, path string) {
	t.Helper()
	got, err := stack.RenderCompose("failcraft-"+SimID, servicesOf(t, presetRaw(t, preset)))
	if err != nil {
		t.Fatal(err)
	}
	if os.Getenv("UPDATE_GOLDENS") != "" {
		if err := os.WriteFile(path, got, 0o600); err != nil {
			t.Fatal(err)
		}
	}
	want, err := os.ReadFile(path) //nolint:gosec // tests pass constant fixture paths
	if err != nil {
		t.Fatal(err)
	}
	if !bytes.Equal(got, want) {
		t.Fatalf("Compose output differs from %s", path)
	}
}

func TestEveryAsyncClientGoesThroughToxiproxy(t *testing.T) {
	svcs := servicesOf(t, presetRaw(t, 8))
	for _, s := range svcs {
		for _, name := range []string{"FAILCRAFT_DSN", "FAILCRAFT_AMQP", "FAILCRAFT_VALKEY", "FAILCRAFT_PAY_URL"} {
			if value := s.Env[name]; value != "" {
				var host string
				var err error
				if name == "FAILCRAFT_VALKEY" {
					host, _, err = net.SplitHostPort(value)
				} else {
					var parsed *url.URL
					parsed, err = url.Parse(value)
					if err == nil {
						host = parsed.Hostname()
					}
				}
				if err != nil || host != toxiproxyName {
					t.Errorf("%s %s does not point at Toxiproxy", s.Name, name)
				}
			}
		}
		for _, secret := range []string{testSecrets.PGSuper, testSecrets.PGApp, testSecrets.Valkey, testSecrets.RabbitMQ, testSecrets.GateKey} {
			if strings.Contains(strings.Join(s.Command, " "), secret) || (s.Health != nil && strings.Contains(strings.Join(s.Health.Test, " "), secret)) {
				t.Errorf("%s put a password in a command or healthcheck", s.Name)
			}
		}
	}
	var proxies []struct{ Name, Listen, Upstream string }
	if err := json.Unmarshal([]byte(byName(t, svcs, toxiproxyName).Files[0].Content), &proxies); err != nil {
		t.Fatal(err)
	}
	want := map[string]string{
		"stock_store-kv": "kv:6379", "order_store-pg": "pg:5432", "outbox_source-pg": "pg:5432",
		"queue_producer-orders": "orders:5672", "queue_consumer-orders": "orders:5672",
		"payment_provider-pay": "pay:8080", "replication-kv-r0": "kv:6379",
	}
	ports := map[string]bool{}
	for _, p := range proxies {
		if ports[p.Listen] || want[p.Name] != p.Upstream {
			t.Errorf("duplicate or unexpected proxy %+v", p)
		}
		ports[p.Listen] = true
		delete(want, p.Name)
	}
	if len(want) != 0 {
		t.Errorf("missing expected proxies: %v", want)
	}
}

func TestRenderAsyncConfigShapes(t *testing.T) {
	for _, tc := range []struct {
		num    int
		name   string
		verify func(*testing.T, map[string]json.RawMessage)
	}{
		{6, "checkout-1", func(t *testing.T, cfg map[string]json.RawMessage) {
			t.Helper()
			var orders checkoutOrderLink
			if err := json.Unmarshal(cfg["orders"], &orders); err != nil || !orders.Expiry || orders.Outbox || orders.BoxID != "pg" {
				t.Fatal("preset 06 checkout did not enable expiry for the SQL order store")
			}
		}},
		{8, "checkout-1", func(t *testing.T, cfg map[string]json.RawMessage) {
			t.Helper()
			var orders checkoutOrderLink
			if err := json.Unmarshal(cfg["orders"], &orders); err != nil || !orders.Expiry || !orders.Outbox || orders.BoxID != "pg" {
				t.Fatal("preset 08 checkout did not enable outbox and expiry for the SQL order store")
			}
			var stock checkoutStoreLink
			if err := json.Unmarshal(cfg["store"], &stock); err != nil || stock.BoxID != "kv" || stock.Kind != "cache_kv" || stock.Isolation != "read_committed" {
				t.Fatal("checkout did not provide Valkey and its order store isolation")
			}
		}},
		{8, "worker-2", func(t *testing.T, cfg map[string]json.RawMessage) {
			t.Helper()
			var orders struct {
				orderConfig
				Expiry bool `json:"expiry"`
			}
			if err := json.Unmarshal(cfg["orders"], &orders); err != nil || !orders.Expiry || orders.Strategy != "conditional_update" {
				t.Fatal("worker did not receive its SQL strategy and expiry option")
			}
			var queue queueConfig
			if err := json.Unmarshal(cfg["queue"], &queue); err != nil || queue.Name != "orders" || queue.BoxID != "orders" {
				t.Fatal("worker did not receive the selected queue config")
			}
			if string(cfg["replica"]) != "2" {
				t.Fatal("worker did not receive its replica index")
			}
		}},
	} {
		t.Run(tc.name, func(t *testing.T) {
			s := byName(t, servicesOf(t, presetRaw(t, tc.num)), tc.name)
			var cfg map[string]json.RawMessage
			if err := json.Unmarshal([]byte(s.Env["FAILCRAFT_CONFIG"]), &cfg); err != nil {
				t.Fatal("invalid service config JSON")
			}
			tc.verify(t, cfg)
		})
	}
}

func TestPoolerFrontsPostgres(t *testing.T) {
	modified := edit(t, presetRaw(t, 4), func(boxes, links []any) ([]any, []any) {
		boxes = append(boxes, map[string]any{"id": "bouncer", "kind": "connection_pooler", "flavor": "pgbouncer", "mode": "transaction",
			"pool_size": 5, "max_client_conn": 32, "pin_prob": 0})
		for _, item := range links {
			l := item.(map[string]any)
			if l["from"] == "checkout" && l["role"] == storeRole {
				l["to"] = "bouncer"
			}
		}
		return boxes, append(links, map[string]any{"from": "bouncer", "to": "pg", "role": upstreamRole})
	})
	svcs := servicesOf(t, modified)
	check := byName(t, svcs, "checkout-1")
	pgb := byName(t, svcs, "bouncer")
	dsn, err := url.Parse(check.Env["FAILCRAFT_DSN"])
	if err != nil || dsn.Host != "fc-toxiproxy:15432" || check.DependsOn["bouncer"] != healthy {
		t.Fatal("checkout bypassed the pooler")
	}
	if pgb.Env["DB_HOST"] != toxiproxyName || pgb.Env["DB_PORT"] != "21432" || pgb.Env["POOL_MODE"] != "transaction" || pgb.DependsOn["pg"] != healthy {
		t.Fatal("the pooler is missing its Postgres upstream or pooling settings")
	}
	conf := byName(t, svcs, toxiproxyName).Files[0].Content
	for _, want := range []string{`"name":"stock_store-bouncer","listen":"0.0.0.0:15432","upstream":"bouncer:5432"`,
		`"name":"upstream-pg","listen":"0.0.0.0:21432","upstream":"pg:5432"`} {
		if !strings.Contains(conf, want) {
			t.Errorf("proxy config missing %s", want)
		}
	}
}

func TestRenderDirectQueueUsesWorkerOrderStore(t *testing.T) {
	raw := edit(t, presetRaw(t, 8), func(boxes, links []any) ([]any, []any) {
		var remainingBoxes, remainingLinks []any
		for _, item := range boxes {
			if item.(map[string]any)["id"] != "relay" {
				remainingBoxes = append(remainingBoxes, item)
			}
		}
		for _, item := range links {
			link := item.(map[string]any)
			if link["from"] != "relay" && (link["from"] != "checkout" || link["role"] != orderRole) {
				remainingLinks = append(remainingLinks, item)
			}
		}
		return remainingBoxes, append(remainingLinks, map[string]any{"from": "checkout", "to": "orders", "role": producerRole})
	})
	s := byName(t, servicesOf(t, raw), "checkout-1")
	var cfg struct {
		Orders checkoutOrderLink `json:"orders"`
		Queue  queueConfig       `json:"queue"`
	}
	if err := json.Unmarshal([]byte(s.Env["FAILCRAFT_CONFIG"]), &cfg); err != nil || cfg.Orders.BoxID != "pg" ||
		cfg.Orders.Outbox || cfg.Queue.Name != "orders" || s.Env["FAILCRAFT_AMQP"] == "" || s.Env["FAILCRAFT_DSN"] == "" {
		t.Fatal("direct checkout did not get the worker's order store and queue producer connection")
	}
}

func TestAsyncLayoutsRequireManagedDocker(t *testing.T) {
	for _, mode := range []RenderOptions{{Own: &OwnPostgres{}}} {
		for n := 5; n <= 8; n++ {
			if _, err := Services(mustDesign(t, presetRaw(t, n)), mode); err == nil || !strings.Contains(err.Error(), "async stock and checkout layouts require") {
				t.Errorf("preset %d should fail the unsupported target gate", n)
			}
		}
	}
}

// PgBouncer renders on Kubernetes (verified on kind): the checkout reaches it through the fault proxy.
func TestPoolerFrontsPostgresOnK8s(t *testing.T) {
	raw := edit(t, presetRaw(t, 4), func(boxes, links []any) ([]any, []any) {
		boxes = append(boxes, map[string]any{"id": "bouncer", "kind": "connection_pooler", "flavor": "pgbouncer", "mode": "transaction",
			"pool_size": 5, "max_client_conn": 32, "pin_prob": 0})
		for _, item := range links {
			if l := item.(map[string]any); l["from"] == "checkout" && l["role"] == storeRole {
				l["to"] = "bouncer"
			}
		}
		return boxes, append(links, map[string]any{"from": "bouncer", "to": "pg", "role": upstreamRole})
	})
	o := renderOpts(t)
	o.Target, o.Namespace = "k8s", "failcraft-flashsale"
	svcs, err := Services(mustDesign(t, raw), o)
	if err != nil {
		t.Fatal(err)
	}
	if pgb := byName(t, svcs, "bouncer"); pgb.Env["DB_HOST"] != toxiproxyName || pgb.Ports[0] != 5432 {
		t.Errorf("pooler env %v ports %v", pgb.Env, pgb.Ports)
	}
}
