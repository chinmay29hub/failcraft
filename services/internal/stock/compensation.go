package stock

import (
	"context"
	"fmt"
	"time"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"
)

// RestoreCancelledKV retries committed cancellations whose Valkey increment still needs acknowledgment.
func RestoreCancelledKV(ctx context.Context, pool *pgxpool.Pool, kv interface {
	ReleaseOnce(ctx context.Context, sku string, qty int64, operation string) error
}, reason string, batch uint32) error {
	rows, err := pool.Query(ctx, `SELECT id, sku, qty, created_at FROM orders
WHERE status = 'cancelled' AND cancel_reason = $1 AND stock_restored_at IS NULL
ORDER BY id LIMIT $2`, reason, int64(batch))
	if err != nil {
		return err
	}
	type release struct {
		id      uint64
		sku     string
		qty     int64
		created time.Time
	}
	pending, err := pgx.CollectRows(rows, func(row pgx.CollectableRow) (release, error) {
		var item release
		err := row.Scan(&item.id, &item.sku, &item.qty, &item.created)
		return item, err
	})
	if err != nil {
		return err
	}
	for _, item := range pending {
		// Include the creation timestamp because reset reuses order IDs.
		operation := fmt.Sprintf("order:%d:%d", item.id, item.created.UnixMicro())
		if err := kv.ReleaseOnce(ctx, item.sku, item.qty, operation); err != nil {
			return fmt.Errorf("restore cancelled order %d: %w", item.id, err)
		}
		if _, err := pool.Exec(ctx, `UPDATE orders SET stock_restored_at = clock_timestamp()
WHERE id = $1 AND created_at = $2 AND stock_restored_at IS NULL`, item.id, item.created); err != nil {
			return err
		}
	}
	return nil
}
