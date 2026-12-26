package flashsale

import (
	"context"
	"errors"
	"fmt"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgconn"
)

// SQL is what *pgx.Conn and *pgxpool.Pool both offer.
type SQL interface {
	QueryRow(ctx context.Context, sql string, args ...any) pgx.Row
	Exec(ctx context.Context, sql string, args ...any) (pgconn.CommandTag, error)
}

const (
	walRetainedSQL = `SELECT pg_wal_lsn_diff(pg_current_wal_lsn(), restart_lsn)::bigint FROM pg_replication_slots WHERE slot_name = $1`
	dropSlotSQL    = `SELECT pg_drop_replication_slot(slot_name) FROM pg_replication_slots WHERE slot_name = $1 AND NOT active`
)

// WALRetainedBytes is the WAL the slot holds back (the metric wal_retained_bytes); 0 when the slot is absent.
func WALRetainedBytes(ctx context.Context, c SQL) (int64, error) {
	var n *int64
	if err := c.QueryRow(ctx, walRetainedSQL, SlotName).Scan(&n); err != nil {
		if errors.Is(err, pgx.ErrNoRows) {
			return 0, nil
		}
		return 0, err
	}
	if n == nil {
		return 0, nil
	}
	return *n, nil
}

// DropSlot drops the slot when it exists and no connector is attached (Reset stops Debezium first).
func DropSlot(ctx context.Context, c SQL) error {
	if _, err := c.Exec(ctx, dropSlotSQL, SlotName); err != nil {
		return fmt.Errorf("drop replication slot %s: %w", SlotName, err)
	}
	return nil
}
