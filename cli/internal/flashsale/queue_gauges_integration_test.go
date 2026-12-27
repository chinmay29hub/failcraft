//go:build integration

package flashsale

import (
	"context"
	"net"
	"os"
	"os/exec"
	"strings"
	"testing"
	"time"

	"github.com/aws/aws-sdk-go-v2/aws"
	"github.com/aws/aws-sdk-go-v2/service/sqs"
	"github.com/nats-io/nats.go"
	"github.com/nats-io/nats.go/jetstream"
	"github.com/testcontainers/testcontainers-go"
	"github.com/testcontainers/testcontainers-go/wait"
	"github.com/twmb/franz-go/pkg/kadm"
	"github.com/twmb/franz-go/pkg/kgo"
	"github.com/valkey-io/valkey-go"

	"github.com/chinmay29hub/failcraft/cli/internal/images"
)

// broker starts one pinned container (stopped when the test ends) and returns its published host:port.
func broker(t *testing.T, image, port string, env map[string]string, cmd []string, ready wait.Strategy) string {
	t.Helper()
	tbl, err := images.Load()
	if err != nil {
		t.Fatal(err)
	}
	ctx := t.Context()
	if os.Getenv("DOCKER_HOST") == "" { // the active Docker context, as the services tests do
		if out, err := exec.CommandContext(ctx, "docker", "context", "inspect", "--format", "{{.Endpoints.docker.Host}}").Output(); err == nil {
			_ = os.Setenv("DOCKER_HOST", strings.TrimSpace(string(out)))
		}
	}
	ctr, err := testcontainers.GenericContainer(ctx, testcontainers.GenericContainerRequest{Started: true, ContainerRequest: testcontainers.ContainerRequest{
		Image: tbl[image].Ref, ExposedPorts: []string{port}, Env: env, Cmd: cmd, WaitingFor: ready,
	}})
	testcontainers.CleanupContainer(t, ctr)
	if err != nil {
		t.Fatal(err)
	}
	addr, err := ctr.PortEndpoint(ctx, port, "")
	if err != nil {
		t.Fatal(err)
	}
	return addr
}

func wantGauges(t *testing.T, g QueueGauges, name string, ready, unacked int) {
	t.Helper()
	r, u, err := g.Queue(t.Context(), name)
	if err != nil || r != ready || u != unacked {
		t.Fatalf("Queue(%q) = (%d, %d, %v), want (%d, %d)", name, r, u, err, ready, unacked)
	}
}

func TestSQSAdminCountsVisibleAndInFlight(t *testing.T) {
	endpoint := "http://" + broker(t, "elasticmq", "9324/tcp", nil, nil, wait.ForListeningPort("9324/tcp"))
	cli := sqs.New(sqs.Options{BaseEndpoint: aws.String(endpoint), Region: "local", Credentials: aws.AnonymousCredentials{}})
	ctx := t.Context()
	for _, q := range []string{"q", "q-dlq"} {
		if _, err := cli.CreateQueue(ctx, &sqs.CreateQueueInput{QueueName: aws.String(q)}); err != nil {
			t.Fatal(err)
		}
		for range 3 {
			if _, err := cli.SendMessage(ctx, &sqs.SendMessageInput{QueueUrl: aws.String(endpoint + "/000000000000/" + q), MessageBody: aws.String("{}")}); err != nil {
				t.Fatal(err)
			}
		}
	}
	if _, err := cli.ReceiveMessage(ctx, &sqs.ReceiveMessageInput{QueueUrl: aws.String(endpoint + "/000000000000/q"), MaxNumberOfMessages: 1}); err != nil {
		t.Fatal(err)
	}
	admin := &SQSAdmin{Endpoint: endpoint}
	wantGauges(t, admin, "q", 2, 1)
	wantGauges(t, admin, "q.dlq", 3, 0) // ".dlq" reads "-dlq"
}

func TestNATSAdminCountsPendingAndAckPending(t *testing.T) {
	addr := broker(t, "nats", "4222/tcp", nil, []string{"-js"}, wait.ForListeningPort("4222/tcp"))
	nc, err := nats.Connect("nats://" + addr)
	if err != nil {
		t.Fatal(err)
	}
	defer nc.Close()
	js, _ := jetstream.New(nc)
	ctx := t.Context()
	if _, err := js.CreateStream(ctx, jetstream.StreamConfig{Name: "q", Subjects: []string{"q.orders"}}); err != nil {
		t.Fatal(err)
	}
	cons, err := js.CreateOrUpdateConsumer(ctx, "q", jetstream.ConsumerConfig{Durable: "workers", AckPolicy: jetstream.AckExplicitPolicy})
	if err != nil {
		t.Fatal(err)
	}
	for range 3 {
		if _, err := js.Publish(ctx, "q.orders", []byte("{}")); err != nil {
			t.Fatal(err)
		}
	}
	batch, err := cons.FetchNoWait(1)
	if err != nil {
		t.Fatal(err)
	}
	for range batch.Messages() {
	}
	wantGauges(t, &NATSAdmin{URL: "nats://" + addr}, "q", 2, 1)
}

func TestStreamsAdminCountsLagAndPending(t *testing.T) {
	addr := broker(t, "valkey", "6379/tcp", nil, []string{"--requirepass", "pw"}, wait.ForListeningPort("6379/tcp"))
	c, err := valkey.NewClient(valkey.ClientOption{InitAddress: []string{addr}, Password: "pw", ForceSingleClient: true, DisableCache: true})
	if err != nil {
		t.Fatal(err)
	}
	defer c.Close()
	ctx := t.Context()
	do := func(args ...string) {
		t.Helper()
		if err := c.Do(ctx, c.B().Arbitrary(args[0]).Args(args[1:]...).Build()).Error(); err != nil {
			t.Fatal(err)
		}
	}
	do("XGROUP", "CREATE", "q", "workers", "0", "MKSTREAM")
	for range 3 {
		do("XADD", "q", "*", "d", "{}")
	}
	do("XREADGROUP", "GROUP", "workers", "c1", "COUNT", "1", "STREAMS", "q", ">")
	wantGauges(t, &StreamsAdmin{Addr: addr, Password: "pw"}, "q", 2, 1)
}

func TestKafkaAdminReportsConsumerLag(t *testing.T) {
	addr := broker(t, "kafka", "9092/tcp", map[string]string{
		"KAFKA_NODE_ID": "1", "KAFKA_PROCESS_ROLES": "broker,controller",
		"KAFKA_LISTENERS": "PLAINTEXT://:9092,CONTROLLER://:9093", "KAFKA_ADVERTISED_LISTENERS": "PLAINTEXT://elsewhere:9092",
		"KAFKA_CONTROLLER_LISTENER_NAMES": "CONTROLLER", "KAFKA_CONTROLLER_QUORUM_VOTERS": "1@localhost:9093",
		"KAFKA_LISTENER_SECURITY_PROTOCOL_MAP":   "CONTROLLER:PLAINTEXT,PLAINTEXT:PLAINTEXT",
		"KAFKA_OFFSETS_TOPIC_REPLICATION_FACTOR": "1", "KAFKA_GROUP_INITIAL_REBALANCE_DELAY_MS": "0",
	}, nil, wait.ForLog("Kafka Server started").WithStartupTimeout(90*time.Second))
	admin := &KafkaAdmin{Addr: addr} // the broker advertises "elsewhere": the admin must dial Addr regardless
	cl, err := kgo.NewClient(kgo.SeedBrokers(addr), kgo.Dialer(func(ctx context.Context, n, _ string) (net.Conn, error) {
		return (&net.Dialer{}).DialContext(ctx, n, addr)
	}))
	if err != nil {
		t.Fatal(err)
	}
	defer cl.Close()
	ctx := t.Context()
	adm := kadm.NewClient(cl)
	if _, err := adm.CreateTopic(ctx, 1, 1, nil, "q"); err != nil {
		t.Fatal(err)
	}
	for range 5 {
		if err := cl.ProduceSync(ctx, &kgo.Record{Topic: "q", Value: []byte("{}")}).FirstErr(); err != nil {
			t.Fatal(err)
		}
	}
	offsets := kadm.Offsets{}
	offsets.Add(kadm.Offset{Topic: "q", Partition: 0, At: 2})
	if _, err := adm.CommitOffsets(ctx, "q-workers", offsets); err != nil {
		t.Fatal(err)
	}
	wantGauges(t, admin, "q", 3, 0)
}
