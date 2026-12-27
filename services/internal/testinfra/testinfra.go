// Package testinfra starts pinned, throwaway service containers for integration tests.
package testinfra

import (
	"context"
	"encoding/json"
	"net/url"
	"os"
	"os/exec"
	"strconv"
	"strings"
	"testing"
	"time"

	"github.com/testcontainers/testcontainers-go"
	tclog "github.com/testcontainers/testcontainers-go/log"
	"github.com/testcontainers/testcontainers-go/modules/rabbitmq"
	"github.com/testcontainers/testcontainers-go/modules/valkey"
	"github.com/testcontainers/testcontainers-go/wait"
)

const imagesJSON = "../../../cli/internal/images/images.json"

// Ref reads a pinned image from the CLI image table.
func Ref(t *testing.T, name string) string {
	t.Helper()
	raw, err := os.ReadFile(imagesJSON)
	if err != nil {
		t.Fatal(err)
	}
	var table map[string]struct {
		Ref string `json:"ref"`
	}
	if err := json.Unmarshal(raw, &table); err != nil {
		t.Fatalf("decode %s: %v", imagesJSON, err)
	}
	ref := table[name].Ref
	if !strings.Contains(ref, "@sha256:") {
		t.Fatalf("%s: no pinned ref for %q", imagesJSON, name)
	}
	return ref
}

// Valkey starts the pinned server and returns its address and test password.
func Valkey(t *testing.T) (addr, password string) {
	t.Helper()
	ctx := t.Context()
	useDockerContext(ctx)
	password = "test"
	ctr, err := valkey.Run(ctx, Ref(t, "valkey"),
		testcontainers.WithLogger(tclog.TestLogger(t)),
		testcontainers.WithCmdArgs("--requirepass", password),
	)
	testcontainers.CleanupContainer(t, ctr)
	if err != nil {
		t.Fatal(err)
	}
	addr, err = ctr.PortEndpoint(ctx, "6379/tcp", "")
	if err != nil {
		t.Fatal(err)
	}
	return addr, password
}

// Memcached starts the pinned server and returns its address.
func Memcached(t *testing.T) string { return plain(t, "memcached", "11211/tcp", nil, nil) }

// DynamoDB starts the pinned DynamoDB Local (in memory) and returns its http endpoint. The image is opt-in: it is
// not OSI licensed, so it runs here only for the tests that name it.
func DynamoDB(t *testing.T) string {
	t.Helper()
	return "http://" + plain(t, "dynamodb-local", "8000/tcp", []string{"-jar", "DynamoDBLocal.jar", "-inMemory", "-sharedDb", "-port", "8000"}, nil)
}

// NATS starts the pinned server with JetStream and returns its nats:// URL.
func NATS(t *testing.T) string {
	t.Helper()
	return "nats://" + plain(t, "nats", "4222/tcp", []string{"-js"}, nil)
}

// ElasticMQ starts the pinned SQS-compatible server and returns its http endpoint.
func ElasticMQ(t *testing.T) string {
	t.Helper()
	return "http://" + plain(t, "elasticmq", "9324/tcp", nil, nil)
}

// Kafka starts one KRaft broker (broker and controller in one node) and returns its host:port. Clients under test
// dial the seed address, so the advertised listener does not need to be reachable from the host.
func Kafka(t *testing.T) string {
	t.Helper()
	ctx := t.Context()
	useDockerContext(ctx)
	req := testcontainers.ContainerRequest{
		Image: Ref(t, "kafka"), ExposedPorts: []string{"9092/tcp"},
		Env: map[string]string{
			"KAFKA_NODE_ID": "1", "KAFKA_PROCESS_ROLES": "broker,controller",
			"KAFKA_LISTENERS": "PLAINTEXT://:9092,CONTROLLER://:9093", "KAFKA_ADVERTISED_LISTENERS": "PLAINTEXT://localhost:9092",
			"KAFKA_CONTROLLER_LISTENER_NAMES": "CONTROLLER", "KAFKA_CONTROLLER_QUORUM_VOTERS": "1@localhost:9093",
			"KAFKA_LISTENER_SECURITY_PROTOCOL_MAP":   "CONTROLLER:PLAINTEXT,PLAINTEXT:PLAINTEXT",
			"KAFKA_OFFSETS_TOPIC_REPLICATION_FACTOR": "1", "KAFKA_TRANSACTION_STATE_LOG_REPLICATION_FACTOR": "1",
			"KAFKA_TRANSACTION_STATE_LOG_MIN_ISR": "1", "KAFKA_GROUP_INITIAL_REBALANCE_DELAY_MS": "0",
		},
		WaitingFor: wait.ForLog("Kafka Server started").WithStartupTimeout(90 * time.Second),
	}
	ctr, err := testcontainers.GenericContainer(ctx, testcontainers.GenericContainerRequest{ContainerRequest: req, Started: true, Logger: tclog.TestLogger(t)})
	testcontainers.CleanupContainer(t, ctr)
	if err != nil {
		t.Fatal(err)
	}
	addr, err := ctr.PortEndpoint(ctx, "9092/tcp", "")
	if err != nil {
		t.Fatal(err)
	}
	return addr
}

func plain(t *testing.T, image, port string, cmd []string, env map[string]string) string {
	t.Helper()
	ctx := t.Context()
	useDockerContext(ctx)
	req := testcontainers.ContainerRequest{
		Image: Ref(t, image), ExposedPorts: []string{port}, Cmd: cmd, Env: env,
		WaitingFor: wait.ForListeningPort(port),
	}
	ctr, err := testcontainers.GenericContainer(ctx, testcontainers.GenericContainerRequest{ContainerRequest: req, Started: true, Logger: tclog.TestLogger(t)})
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

// RabbitMQ starts the pinned broker with the test user and management plugin.
func RabbitMQ(t *testing.T) (amqpURL, mgmtURL string) {
	t.Helper()
	ctx := t.Context()
	useDockerContext(ctx)
	ctr, err := rabbitmq.Run(ctx, Ref(t, "rabbitmq"),
		testcontainers.WithLogger(tclog.TestLogger(t)),
		rabbitmq.WithAdminUsername("test"), rabbitmq.WithAdminPassword("test"),
	)
	testcontainers.CleanupContainer(t, ctr)
	if err != nil {
		t.Fatal(err)
	}
	endpoint, err := ctr.PortEndpoint(ctx, rabbitmq.DefaultAMQPPort, "")
	if err != nil {
		t.Fatal(err)
	}
	value := url.URL{Scheme: "amqp", Host: endpoint, User: url.UserPassword("test", "test")}
	mgmtURL, err = ctr.PortEndpoint(ctx, rabbitmq.DefaultHTTPPort, "http")
	if err != nil {
		t.Fatal(err)
	}
	return value.String(), mgmtURL
}

// PgBouncer fronts the throwaway database addressed by appDSN.
func PgBouncer(t *testing.T, appDSN, mode string, poolSize int) string {
	t.Helper()
	_, dsn := startPgBouncer(t, appDSN, mode, poolSize)
	return dsn
}

func startPgBouncer(t *testing.T, appDSN, mode string, poolSize int) (testcontainers.Container, string) {
	t.Helper()
	ctx := t.Context()
	useDockerContext(ctx)
	upstream, err := url.Parse(appDSN)
	if err != nil {
		t.Fatal("parse test database DSN")
	}
	port, err := strconv.Atoi(upstream.Port())
	if err != nil || upstream.User == nil || upstream.Path == "" {
		t.Fatal("test database DSN requires a mapped port, user and database")
	}
	password, ok := upstream.User.Password()
	if !ok {
		t.Fatal("test database DSN requires a password")
	}
	// The test database is exposed on a random host port, reachable via the testcontainers forwarder.
	env := map[string]string{
		"DB_HOST":                 testcontainers.HostInternal,
		"DB_PORT":                 strconv.Itoa(port),
		"DB_NAME":                 strings.TrimPrefix(upstream.Path, "/"),
		"DB_USER":                 upstream.User.Username(),
		"DB_PASSWORD":             password,
		"POOL_MODE":               mode,
		"DEFAULT_POOL_SIZE":       strconv.Itoa(poolSize),
		"MAX_CLIENT_CONN":         "100",
		"MAX_PREPARED_STATEMENTS": "200",
		"AUTH_TYPE":               "scram-sha-256",
		"ADMIN_USERS":             upstream.User.Username(),
		"SERVER_TLS_SSLMODE":      "disable",
	}
	ctr, err := testcontainers.Run(ctx, Ref(t, "pgbouncer"),
		testcontainers.WithLogger(tclog.TestLogger(t)),
		testcontainers.WithEnv(env), testcontainers.WithHostPortAccess(port),
		testcontainers.WithExposedPorts("5432/tcp"), testcontainers.WithWaitStrategy(wait.ForListeningPort("5432/tcp")),
	)
	testcontainers.CleanupContainer(t, ctr)
	if err != nil {
		t.Fatal(err)
	}
	endpoint, err := ctr.PortEndpoint(ctx, "5432/tcp", "")
	if err != nil {
		t.Fatal(err)
	}
	upstream.Host = endpoint
	return ctr, upstream.String()
}

// Testcontainers ignores Docker CLI contexts. Keep an explicit DOCKER_HOST override.
func useDockerContext(ctx context.Context) {
	if os.Getenv("DOCKER_HOST") != "" {
		return
	}
	out, err := exec.CommandContext(ctx, "docker", "context", "inspect", "--format", "{{.Endpoints.docker.Host}}").Output()
	if host := strings.TrimSpace(string(out)); err == nil && host != "" {
		_ = os.Setenv("DOCKER_HOST", host)
	}
}
