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
