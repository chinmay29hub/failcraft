package flashsale

import (
	"encoding/json"
	"fmt"
	"net/url"

	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

func init() {
	register(KindTech{"queue_stream", "kafka"}, (*renderer).kafka)
	register(KindTech{"queue_stream", "redpanda"}, (*renderer).redpanda)
	register(KindTech{"queue_stream", "nats"}, (*renderer).nats)
	register(KindTech{"queue_stream", "redis_streams"}, (*renderer).redisStreams)
	register(KindTech{"queue_stream", "sqs"}, (*renderer).elasticMQ)
}

const kafkaPort = 9092

// kafka renders one KRaft node: broker and controller in one container, so there is no ZooKeeper and no second node.
func (r *renderer) kafka(b Box) ([]stack.Service, error) {
	s, err := r.base(b, b.ID, b.Kind, "kafka")
	if err != nil {
		return nil, err
	}
	s.Env = map[string]string{
		"KAFKA_NODE_ID": "1", "KAFKA_PROCESS_ROLES": "broker,controller",
		"KAFKA_LISTENERS":                        "PLAINTEXT://:9092,CONTROLLER://:9093",
		"KAFKA_ADVERTISED_LISTENERS":             fmt.Sprintf("PLAINTEXT://%s:%d", b.ID, kafkaPort),
		"KAFKA_CONTROLLER_LISTENER_NAMES":        "CONTROLLER",
		"KAFKA_CONTROLLER_QUORUM_VOTERS":         "1@localhost:9093",
		"KAFKA_LISTENER_SECURITY_PROTOCOL_MAP":   "CONTROLLER:PLAINTEXT,PLAINTEXT:PLAINTEXT",
		"KAFKA_OFFSETS_TOPIC_REPLICATION_FACTOR": "1", "KAFKA_TRANSACTION_STATE_LOG_REPLICATION_FACTOR": "1",
		"KAFKA_TRANSACTION_STATE_LOG_MIN_ISR": "1", "KAFKA_GROUP_INITIAL_REBALANCE_DELAY_MS": "0",
		"KAFKA_AUTO_CREATE_TOPICS_ENABLE": "false", "KAFKA_HEAP_OPTS": "-Xms256m -Xmx512m",
	}
	s.Ports = []int{kafkaPort}
	s.Health = &stack.Health{
		Test:      []string{"CMD", "/opt/kafka/bin/kafka-topics.sh", "--bootstrap-server", "localhost:9092", "--list"},
		IntervalS: 5, TimeoutS: 10, Retries: 24,
	}
	if r.k8s() { // the JVM health script takes longer than any probe timeout on a CPU-shared node; the open port is the broker's last startup step
		s.Health = &stack.Health{Test: []string{"CMD", "bash", "-c", "exec 3<>/dev/tcp/127.0.0.1/9092"}, IntervalS: 5, TimeoutS: 5, Retries: 60}
	}
	s.MemEstimateMiB = 700
	return []stack.Service{s}, nil
}

// redpanda speaks Kafka's protocol, so the services use the Kafka client against it. Its image is opt-in (BSL).
func (r *renderer) redpanda(b Box) ([]stack.Service, error) {
	s, err := r.base(b, b.ID, b.Kind, "redpanda")
	if err != nil {
		return nil, err
	}
	s.Command = []string{
		"redpanda", "start", "--mode", "dev-container", "--smp", "1", "--memory", "512M", "--reserve-memory", "0M",
		"--kafka-addr", "internal://0.0.0.0:9092", "--advertise-kafka-addr", fmt.Sprintf("internal://%s:%d", b.ID, kafkaPort),
	}
	s.Ports = []int{kafkaPort}
	s.Health = &stack.Health{Test: []string{"CMD", "rpk", "cluster", "info"}, IntervalS: 5, TimeoutS: 10, Retries: 24}
	s.MemEstimateMiB = 700
	return []stack.Service{s}, nil
}

const natsConf = `jetstream {
  store_dir: "/tmp/nats"
}
authorization {
  user: failcraft
  password: $NATS_PASSWORD
}
`

// nats renders JetStream with one user. The image has no shell, so it has no exec health check; the services
// retry their first connection (mq.Open) instead.
func (r *renderer) nats(b Box) ([]stack.Service, error) {
	if r.o.Secrets.RabbitMQ == "" {
		return nil, fmt.Errorf("box %s: broker credentials are required", b.ID)
	}
	s, err := r.base(b, b.ID, b.Kind, "nats")
	if err != nil {
		return nil, err
	}
	s.Command = []string{"--config", "/etc/nats/nats.conf"}
	s.Env = map[string]string{"NATS_PASSWORD": r.o.Secrets.RabbitMQ}
	s.Files = []stack.File{{Target: "/etc/nats/nats.conf", Content: natsConf}}
	s.Ports = []int{4222}
	s.MemEstimateMiB = 64
	return []stack.Service{s}, nil
}

// redisStreams runs Streams on the Valkey image and topology (no replicas), under the queue box.
func (r *renderer) redisStreams(b Box) ([]stack.Service, error) {
	out, err := r.respServer(b, "valkey", "valkey-server", "valkey-cli")
	for i := range out {
		out[i].Kind = b.Kind
	}
	return out, err
}

// elasticMQ renders the native-image SQS emulator; its own /health endpoint backs the check.
func (r *renderer) elasticMQ(b Box) ([]stack.Service, error) {
	s, err := r.base(b, b.ID, b.Kind, "elasticmq")
	if err != nil {
		return nil, err
	}
	s.Ports = []int{elasticMQPort}
	s.Health = &stack.Health{Test: []string{"CMD", "wget", "-q", "-O", "/dev/null", "http://127.0.0.1:9324/health"}, IntervalS: 2, TimeoutS: 3, Retries: 30}
	s.MemEstimateMiB = 160
	return []stack.Service{s}, nil
}

const elasticMQPort = 9324

// QueuePort is the container port the broker of a queue_stream listens on (its tech or broker kind).
func QueuePort(tech string) int { return queuePort(tech) }

// queuePort is the port a queue_stream's broker listens on, for the fault proxy and the published port.
func queuePort(tech string) int {
	switch tech {
	case "kafka", "redpanda":
		return kafkaPort
	case "nats":
		return 4222
	case "redis_streams":
		return 6379
	case "sqs":
		return elasticMQPort
	}
	return 5672
}

// brokerURL is the address services get in FAILCRAFT_AMQP, whatever the broker: the scheme names the protocol.
func (r *renderer) brokerURL(kind, host string) (string, error) {
	u := url.URL{Host: host}
	switch kind {
	case "rabbitmq":
		u.Scheme, u.User = "amqp", url.UserPassword("failcraft", r.o.Secrets.RabbitMQ)
	case "kafka":
		u.Scheme = "kafka"
	case "nats":
		u.Scheme, u.User = "nats", url.UserPassword("failcraft", r.o.Secrets.RabbitMQ)
	case "redis_streams":
		u.Scheme, u.User = "redis", url.UserPassword("", r.o.Secrets.Valkey)
	case "sqs":
		u.Scheme = "http"
	default:
		return "", fmt.Errorf("broker %q has no real-mode implementation", kind)
	}
	return u.String(), nil
}

func brokerKind(raw json.RawMessage) string {
	var k designKind
	_ = json.Unmarshal(raw, &k)
	return k.Kind
}
