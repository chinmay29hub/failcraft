package flashsale

import (
	"strings"
	"testing"

	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

// queueDesign is preset 8 with its queue box swapped to broker (and tech).
func queueDesign(t *testing.T, broker map[string]any, tech string) Design {
	t.Helper()
	raw := setBox(t, presetRaw(t, 8), "orders", func(b map[string]any) {
		b["broker"] = broker
		if tech != "" {
			b["tech"] = tech
		}
	})
	d := mustDesign(t, raw)
	if got := d.Unsupported(); len(got) != 0 {
		t.Fatalf("Unsupported() = %v", got)
	}
	return d
}

var (
	kafkaBroker = map[string]any{"kind": "kafka", "partitions": 6, "key": "sku", "rebalance": "classic", "rebalance_ms": 3000, "commit": "after_process", "consumer": "group"}
	natsBroker  = map[string]any{"kind": "nats", "ack_wait_ms": 2000, "max_deliver": 3, "max_ack_pending": 10}
	rsBroker    = map[string]any{"kind": "redis_streams", "autoclaim_idle_ms": 500, "autoclaim_interval_ms": 100}
	sqsBroker   = map[string]any{"kind": "sqs", "visibility_timeout_ms": 2000, "max_receive_count": 3, "dead_letter": true}
)

func TestRenderKafkaKRaftSingleNode(t *testing.T) {
	svcs, err := Services(queueDesign(t, kafkaBroker, ""), renderOpts(t))
	if err != nil {
		t.Fatal(err)
	}
	k := byName(t, svcs, "orders")
	if k.Env["KAFKA_PROCESS_ROLES"] != "broker,controller" || k.Env["KAFKA_ADVERTISED_LISTENERS"] != "PLAINTEXT://orders:9092" ||
		k.Env["KAFKA_CONTROLLER_QUORUM_VOTERS"] != "1@localhost:9093" {
		t.Errorf("kafka env %v", k.Env)
	}
	if !strings.Contains(strings.Join(k.Health.Test, " "), "kafka-topics.sh --bootstrap-server localhost:9092 --list") {
		t.Errorf("health %v", k.Health.Test)
	}
	want, _, _ := renderOpts(t).Images.Resolve("kafka")
	if k.Image != want {
		t.Errorf("image %q, want %q", k.Image, want)
	}
	for _, name := range []string{"worker-1", "outbox-relay-1", "checkout-1"} {
		if s, ok := findService(svcs, name); ok && s.Env["FAILCRAFT_AMQP"] != "" && !strings.HasPrefix(s.Env["FAILCRAFT_AMQP"], "kafka://fc-toxiproxy:") {
			t.Errorf("%s FAILCRAFT_AMQP = %q", name, s.Env["FAILCRAFT_AMQP"])
		}
	}
	w := byNameWithPrefix(t, svcs, "worker")
	if !strings.HasPrefix(w.Env["FAILCRAFT_AMQP"], "kafka://fc-toxiproxy:") || !strings.Contains(w.Env["FAILCRAFT_CONFIG"], `"kind":"kafka"`) {
		t.Errorf("worker env %v", w.Env)
	}
	if tp := byName(t, svcs, ToxiproxyService); !strings.Contains(tp.Files[0].Content, `"upstream":"orders:9092"`) {
		t.Errorf("toxiproxy %s", tp.Files[0].Content)
	}
}

func TestRenderRedpandaIsOptIn(t *testing.T) {
	o := renderOpts(t)
	d := queueDesign(t, kafkaBroker, "redpanda")
	svcs, err := Services(d, o)
	if err != nil {
		t.Fatal(err)
	}
	s := byName(t, svcs, "orders")
	im := o.Images["redpanda"]
	if s.Image != im.Ref || im.OptIn == "" {
		t.Fatalf("image %q, table %+v: the preflight refuses an opt_in image without --opt-in redpanda", s.Image, im)
	}
	if !strings.Contains(strings.Join(s.Command, " "), "--advertise-kafka-addr internal://orders:9092") {
		t.Errorf("command %v", s.Command)
	}
	w := byNameWithPrefix(t, svcs, "worker")
	if !strings.HasPrefix(w.Env["FAILCRAFT_AMQP"], "kafka://") {
		t.Errorf("worker speaks %q to Redpanda, want the Kafka protocol", w.Env["FAILCRAFT_AMQP"])
	}
}

func TestRenderOtherBrokers(t *testing.T) {
	o := renderOpts(t)
	for _, c := range []struct {
		name   string
		broker map[string]any
		image  string
		scheme string
		port   string
	}{
		{"nats", natsBroker, "nats", "nats://failcraft:" + testSecrets.RabbitMQ + "@", ":4222"},
		{"redis_streams", rsBroker, "valkey", "redis://:" + testSecrets.Valkey + "@", ":6379"},
		{"sqs", sqsBroker, "elasticmq", "http://", ":9324"},
	} {
		svcs, err := Services(queueDesign(t, c.broker, ""), o)
		if err != nil {
			t.Fatalf("%s: %v", c.name, err)
		}
		q := byName(t, svcs, "orders")
		if want, _, _ := o.Images.Resolve(c.image); q.Image != want || q.Kind != "queue_stream" {
			t.Errorf("%s: service %q kind %q, want image %q", c.name, q.Image, q.Kind, want)
		}
		w := byNameWithPrefix(t, svcs, "worker")
		if !strings.HasPrefix(w.Env["FAILCRAFT_AMQP"], c.scheme+"fc-toxiproxy:") {
			t.Errorf("%s: worker FAILCRAFT_AMQP = %q, want prefix %q", c.name, w.Env["FAILCRAFT_AMQP"], c.scheme)
		}
		if tp := byName(t, svcs, ToxiproxyService); !strings.Contains(tp.Files[0].Content, `"upstream":"orders`+c.port+`"`) {
			t.Errorf("%s: toxiproxy %s", c.name, tp.Files[0].Content)
		}
	}
}

func TestRenderNATSHidesPasswordFromConfigFile(t *testing.T) {
	svcs, err := Services(queueDesign(t, natsBroker, ""), renderOpts(t))
	if err != nil {
		t.Fatal(err)
	}
	n := byName(t, svcs, "orders")
	if strings.Contains(n.Files[0].Content, testSecrets.RabbitMQ) || n.Env["NATS_PASSWORD"] != testSecrets.RabbitMQ || !strings.Contains(n.Files[0].Content, "$NATS_PASSWORD") {
		t.Errorf("nats config %q env %v", n.Files[0].Content, n.Env)
	}
}

func TestQueuePortPerTech(t *testing.T) {
	for tech, want := range map[string]int{"rabbitmq": 5672, "kafka": 9092, "redpanda": 9092, "nats": 4222, "redis_streams": 6379, "sqs": 9324} {
		if got := storePort("queue_stream", tech); got != want {
			t.Errorf("storePort(queue_stream, %s) = %d, want %d", tech, got, want)
		}
	}
}

func TestRealSupportListsBrokers(t *testing.T) {
	have := map[string]bool{}
	for _, k := range RealSupport() {
		if k.Kind == "queue_stream" {
			have[k.Tech] = true
		}
	}
	for _, tech := range []string{"rabbitmq", "kafka", "redpanda", "nats", "redis_streams", "sqs"} {
		if !have[tech] {
			t.Errorf("RealSupport lacks queue_stream/%s", tech)
		}
	}
}

func findService(svcs []stack.Service, name string) (stack.Service, bool) {
	for _, s := range svcs {
		if s.Name == name {
			return s, true
		}
	}
	return stack.Service{}, false
}

func byNameWithPrefix(t *testing.T, svcs []stack.Service, prefix string) stack.Service {
	t.Helper()
	for _, s := range svcs {
		if strings.HasPrefix(s.Name, prefix) {
			return s
		}
	}
	t.Fatalf("no service with prefix %q", prefix)
	return stack.Service{}
}

// KEDA reads FAILCRAFT_AMQP from the keda namespace, so on k8s the broker host must be cluster-qualified.
func TestRenderK8sBrokerURLIsQualified(t *testing.T) {
	o := renderOpts(t)
	o.Target, o.Namespace = "k8s", "failcraft-flashsale"
	svcs, err := Services(mustDesign(t, presetRaw(t, 8)), o)
	if err != nil {
		t.Fatal(err)
	}
	if got := byNameWithPrefix(t, svcs, "worker").Env["FAILCRAFT_AMQP"]; !strings.Contains(got, "@fc-toxiproxy.failcraft-flashsale.svc.cluster.local:") {
		t.Errorf("FAILCRAFT_AMQP = %q", got)
	}
}

// k8sBrokerServices renders preset 8 on Kubernetes with its queue's broker replaced.
func k8sBrokerServices(t *testing.T, broker map[string]any) []stack.Service {
	t.Helper()
	raw := edit(t, presetRaw(t, 8), func(boxes, links []any) ([]any, []any) {
		for _, b := range boxes {
			if m := b.(map[string]any); m["kind"] == "queue_stream" {
				m["broker"] = broker
			}
		}
		return boxes, links
	})
	o := renderOpts(t)
	o.Target, o.Namespace = "k8s", "failcraft-flashsale"
	svcs, err := Services(mustDesign(t, raw), o)
	if err != nil {
		t.Fatal(err)
	}
	return svcs
}

// The SQS client takes only a single-label host, so on k8s its URL keeps the short Service name; ElasticMQ now runs there.
func TestRenderK8sSQSKeepsShortHost(t *testing.T) {
	svcs := k8sBrokerServices(t, map[string]any{"kind": "sqs", "visibility_timeout_ms": 30000, "max_receive_count": 5, "dead_letter": true})
	if got := byNameWithPrefix(t, svcs, "worker").Env["FAILCRAFT_AMQP"]; !strings.HasPrefix(got, "http://fc-toxiproxy:") {
		t.Errorf("FAILCRAFT_AMQP = %q", got)
	}
	if byNameWithPrefix(t, svcs, "orders").Kind != "queue_stream" {
		t.Error("no ElasticMQ service")
	}
}

// The Kafka JVM health script outlasts any probe timeout on a shared node: Kubernetes checks the port instead.
func TestRenderK8sKafkaProbeIsTCP(t *testing.T) {
	svcs := k8sBrokerServices(t, map[string]any{"kind": "kafka", "partitions": 3, "key": "order", "rebalance": "consumer",
		"rebalance_ms": 3000, "commit": "after_process", "consumer": "group"})
	h := byNameWithPrefix(t, svcs, "orders").Health
	if h == nil || !strings.Contains(strings.Join(h.Test, " "), "/dev/tcp/127.0.0.1/9092") {
		t.Errorf("health = %+v", h)
	}
}
