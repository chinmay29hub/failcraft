//go:build integration

package flashsale

import (
	"context"
	"os/exec"
	"strings"
	"testing"
	"time"

	"github.com/jackc/pgx/v5"
)

// TestDownDropsReplicationSlot runs one throwaway Postgres container with logical WAL.
func TestDownDropsReplicationSlot(t *testing.T) {
	ref, _, err := renderOpts(t).Images.Resolve("postgres")
	if err != nil {
		t.Fatal(err)
	}
	out, err := exec.Command("docker", "run", "-d", "--rm", "-p", "127.0.0.1::5432", "-e", "POSTGRES_PASSWORD=t",
		ref, "postgres", "-c", "wal_level=logical").Output()
	if err != nil {
		t.Skipf("docker: %v", err)
	}
	id := strings.TrimSpace(string(out))
	t.Cleanup(func() { _ = exec.Command("docker", "rm", "-f", id).Run() })
	port, _ := exec.Command("docker", "port", id, "5432/tcp").Output()
	dsn := "postgres://postgres:t@" + strings.Split(strings.TrimSpace(strings.Split(string(port), "\n")[0]), "\n")[0] + "/postgres?sslmode=disable"
	ctx, cancel := context.WithTimeout(context.Background(), 90*time.Second)
	defer cancel()
	var conn *pgx.Conn
	for ; ; time.Sleep(time.Second) {
		if conn, err = pgx.Connect(ctx, dsn); err == nil {
			break
		}
		if ctx.Err() != nil {
			t.Fatal(err)
		}
	}
	defer conn.Close(ctx)
	if _, err := conn.Exec(ctx, `SELECT pg_create_logical_replication_slot($1, 'pgoutput')`, SlotName); err != nil {
		t.Fatal(err)
	}
	if n, err := WALRetainedBytes(ctx, conn); err != nil || n < 0 {
		t.Fatalf("retained %d, %v", n, err)
	}
	if err := DropSlot(ctx, conn); err != nil {
		t.Fatal(err)
	}
	var left int
	_ = conn.QueryRow(ctx, `SELECT count(*) FROM pg_replication_slots WHERE slot_name=$1`, SlotName).Scan(&left)
	if left != 0 {
		t.Errorf("slot still there")
	}
	if n, err := WALRetainedBytes(ctx, conn); err != nil || n != 0 {
		t.Errorf("absent slot: %d, %v", n, err)
	}
}
