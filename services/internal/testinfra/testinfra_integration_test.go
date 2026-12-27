//go:build integration

package testinfra

import (
	"context"
	"encoding/json"
	"fmt"
	"net/http"
	"net/url"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/jackc/pgx/v5"
	amqp "github.com/rabbitmq/amqp091-go"
	"github.com/valkey-io/valkey-go"

	"github.com/chinmay29hub/failcraft/services/internal/testpg"
)

func TestValkeyStarts(t *testing.T) {
	addr, password := Valkey(t)
	options := valkey.ClientOption{InitAddress: []string{addr}, ForceSingleClient: true, DisableCache: true}
	options.Password = password
	client, err := valkey.NewClient(options)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(client.Close)
	pong, err := client.Do(t.Context(), client.B().Ping().Build()).ToString()
	if err != nil || pong != "PONG" {
		t.Fatalf("authenticated PING = %q, %v", pong, err)
	}

	options.Password = ""
	unauthenticated, err := valkey.NewClient(options)
	if err == nil {
		t.Cleanup(unauthenticated.Close)
		err = unauthenticated.Do(t.Context(), unauthenticated.B().Ping().Build()).Error()
	}
	if err == nil || !strings.Contains(err.Error(), "NOAUTH") {
		t.Fatalf("unauthenticated PING error = %v, want NOAUTH", err)
	}
}

func TestRabbitMQStarts(t *testing.T) {
	amqpURL, mgmtURL := RabbitMQ(t)
	conn, err := amqp.Dial(amqpURL)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = conn.Close() })
	ch, err := conn.Channel()
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = ch.Close() })
	queue, err := ch.QueueDeclare("testinfra-quorum", true, false, false, false, amqp.Table{
		"x-queue-type": "quorum", "x-delivery-limit": int32(2),
	})
	if err != nil {
		t.Fatal(err)
	}
	if err := ch.Confirm(false); err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(t.Context(), 20*time.Second)
	defer cancel()
	confirmation, err := ch.PublishWithDeferredConfirmWithContext(ctx, "", queue.Name, true, false, amqp.Publishing{
		Body: []byte("hello"), DeliveryMode: amqp.Persistent,
	})
	if err != nil {
		t.Fatal(err)
	}
	acked, err := confirmation.WaitContext(ctx)
	if err != nil || !acked {
		t.Fatalf("publisher confirm = %v, %v", acked, err)
	}

	// The management plugin publishes queue statistics on a separate interval.
	ticker := time.NewTicker(200 * time.Millisecond)
	defer ticker.Stop()
	for {
		messages, err := rabbitMQMessages(ctx, mgmtURL+"/api/queues/%2F/"+url.PathEscape(queue.Name))
		if err != nil {
			t.Fatal(err)
		}
		if messages == 1 {
			return
		}
		select {
		case <-ctx.Done():
			t.Fatalf("management reported %d messages, want 1", messages)
		case <-ticker.C:
		}
	}
}

func rabbitMQMessages(ctx context.Context, endpoint string) (int, error) {
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, endpoint, nil)
	if err != nil {
		return 0, err
	}
	req.SetBasicAuth("test", "test")
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		return 0, err
	}
	defer func() { _ = resp.Body.Close() }()
	if resp.StatusCode != http.StatusOK {
		return 0, fmt.Errorf("read RabbitMQ queue: %s", resp.Status)
	}
	var queue struct {
		Messages int `json:"messages"`
	}
	err = json.NewDecoder(resp.Body).Decode(&queue)
	return queue.Messages, err
}

func TestPgBouncerTransactionMode(t *testing.T) {
	_, appDSN := testpg.Start(t, 20)
	dsn := PgBouncer(t, appDSN, "transaction", 5)
	ctx, cancel := context.WithTimeout(t.Context(), 45*time.Second)
	defer cancel()

	const clients = 50
	failures := make(chan error, clients)
	var workers sync.WaitGroup
	for range clients {
		workers.Go(func() {
			if err := queryPgBouncer(ctx, dsn); err != nil {
				failures <- err
			}
		})
	}
	workers.Wait()
	close(failures)
	for err := range failures {
		t.Error(err)
	}
	if t.Failed() {
		return
	}

	config, err := pgx.ParseConfig(dsn)
	if err != nil {
		t.Fatal(err)
	}
	database := config.Database
	config.Database = "pgbouncer"
	config.DefaultQueryExecMode = pgx.QueryExecModeSimpleProtocol
	admin, err := pgx.ConnectConfig(ctx, config)
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = admin.Close(ctx) }()
	rows, err := admin.Query(ctx, "SHOW POOLS")
	if err != nil {
		t.Fatal(err)
	}
	defer rows.Close()
	var name string
	var active, idle, used int
	columns := map[string]any{"database": &name, "sv_active": &active, "sv_idle": &idle, "sv_used": &used}
	fields := rows.FieldDescriptions()
	destinations := make([]any, len(fields))
	for i, field := range fields {
		destinations[i] = columns[field.Name] // pgx ignores columns with nil destinations.
		delete(columns, field.Name)
	}
	if len(columns) != 0 {
		t.Fatal("SHOW POOLS is missing expected columns")
	}
	for rows.Next() {
		if err := rows.Scan(destinations...); err != nil {
			t.Fatal(err)
		}
		if name == database {
			if total := active + idle + used; total < 1 || total > 5 {
				t.Fatalf("database %q has %d server connections, want 1 to 5", database, total)
			}
			return
		}
	}
	if err := rows.Err(); err != nil {
		t.Fatal(err)
	}
	t.Fatalf("no pool for database %q", database)
}

func queryPgBouncer(ctx context.Context, dsn string) error {
	conn, err := pgx.Connect(ctx, dsn)
	if err != nil {
		return err
	}
	defer func() { _ = conn.Close(ctx) }()
	for want := range 20 {
		var got int
		if err := conn.QueryRow(ctx, "SELECT $1::int", want).Scan(&got); err != nil {
			return err
		}
		if got != want {
			return fmt.Errorf("query returned %d, want %d", got, want)
		}
	}
	return nil
}

func TestPgBouncerImageHasHealthTool(t *testing.T) {
	_, appDSN := testpg.Start(t, 20)
	ctr, _ := startPgBouncer(t, appDSN, "transaction", 5)
	code, _, err := ctr.Exec(t.Context(), []string{"pg_isready", "--version"})
	if err != nil || code != 0 {
		t.Fatalf("pg_isready --version returned code %d, error %v", code, err)
	}
}
