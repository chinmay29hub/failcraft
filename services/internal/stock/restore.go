// Package stock contains the SQL stock compensation shared by real-mode services.
package stock

import (
	"context"
	"fmt"

	"github.com/jackc/pgx/v5"
)

// RestoreTx returns an order's stock in the caller's transaction. The caller must first guard the
// order's status transition so that only one compensation can restore it.
func RestoreTx(ctx context.Context, tx pgx.Tx, strategyKind string, order uint64) error {
	var query string
	switch strategyKind {
	case "group_commit", "conditional_update", "naive_rmw", "select_for_update":
		query = `UPDATE skus SET stock = skus.stock + orders.qty
			FROM orders WHERE orders.id = $1 AND skus.id = orders.sku`
	case "optimistic":
		// An optimistic purchase that read before this restore must retry its versioned write.
		query = `UPDATE skus SET stock = skus.stock + orders.qty, version = skus.version + 1
			FROM orders WHERE orders.id = $1 AND skus.id = orders.sku`
	case "bucketed":
		query = `UPDATE stock_buckets SET stock = stock_buckets.stock + orders.qty FROM orders
			WHERE orders.id = $1 AND stock_buckets.sku = orders.sku AND stock_buckets.bucket = orders.bucket`
	case "row_per_unit":
		query = `UPDATE units SET status = 'free', order_id = NULL WHERE order_id = $1`
	default:
		return fmt.Errorf("restore order %d: no SQL restore for %q", order, strategyKind)
	}
	result, err := tx.Exec(ctx, query, order)
	if err != nil {
		return err
	}
	if result.RowsAffected() == 0 {
		return fmt.Errorf("restore order %d: no stock for %q", order, strategyKind)
	}
	return nil
}
