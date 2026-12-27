package run

import (
	"context"
	"fmt"
	"time"

	"github.com/jackc/pgx/v5"

	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
)

// CDC is the Debezium relay of a cdc outbox_relay. A run has no HTTP endpoints to reset it: the stack stops it,
// drops its replication slot and starts a fresh container, whose offsets file is new, so the connector begins at the
// head of the WAL with an empty outbox and the second run starts clean.
type CDC struct {
	Box      string
	Stop     func(ctx context.Context) error // kill the container: the connector goes down and the slot goes inactive
	Recreate func(ctx context.Context) error // remove it and its offsets, start a new one and wait until it is healthy
}

// cdcSettle is how long a new outbox row may wait for the connector before the run counts it as undelivered.
const cdcSettle = time.Second

// walGauge is wal_retained_bytes{box}: the WAL the Debezium slot holds back. It grows while the connector is down.
func (s *AsyncStores) walGauge(ctx context.Context, conn *pgx.Conn, values map[string]float64) error {
	n, err := flashsale.WALRetainedBytes(ctx, conn)
	if err != nil {
		return err
	}
	values[flashsale.MetricID("wal_retained_bytes", "box", s.CDC.Box)] = float64(n)
	return nil
}

// cdcPending counts the rows written within cdcSettle: a cdc relay has no sent_at to count, so a row is
// in flight until it is a second old. shortcut: assumes the connector delivers within a second; read the slot's
// confirmed_flush_lsn against the row's commit position if a slower connector must be waited for.
func cdcPending(ctx context.Context, conn *pgx.Conn) (int64, error) {
	var n int64
	err := conn.QueryRow(ctx, "SELECT count(*) FROM outbox WHERE created_at > clock_timestamp() - $1::interval", fmt.Sprintf("%d ms", cdcSettle.Milliseconds())).Scan(&n)
	return n, err
}

// stopCDC takes the connector down before a reset.
func (s *AsyncStores) stopCDC(ctx context.Context) error {
	if s.CDC == nil {
		return nil
	}
	return s.CDC.Stop(ctx)
}

// restartCDC drops the slot of the stopped connector (waiting for its walsender to go away) and starts a new one.
func (s *AsyncStores) restartCDC(ctx context.Context, conn *pgx.Conn) error {
	if s.CDC == nil {
		return nil
	}
	deadline := time.Now().Add(30 * time.Second)
	for {
		if err := flashsale.DropSlot(ctx, conn); err != nil {
			return err
		}
		var slots int
		if err := conn.QueryRow(ctx, "SELECT count(*) FROM pg_replication_slots WHERE slot_name = $1", flashsale.SlotName).Scan(&slots); err != nil {
			return err
		}
		if slots == 0 {
			break
		}
		if time.Now().After(deadline) {
			return fmt.Errorf("replication slot %s is still held by a walsender", flashsale.SlotName)
		}
		select {
		case <-ctx.Done():
			return ctx.Err()
		case <-time.After(250 * time.Millisecond):
		}
	}
	return s.CDC.Recreate(ctx)
}
