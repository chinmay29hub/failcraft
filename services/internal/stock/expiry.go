package stock

import (
	"context"
	"math"
	"time"

	"github.com/jackc/pgx/v5"
)

// StampExpiry stores the hold deadline in the same transaction as the order.
func StampExpiry(ctx context.Context, tx pgx.Tx, windowMS uint64, orders ...uint64) error {
	window := float64(windowMS)
	// PostgreSQL stores the interval time component in signed microseconds.
	if window >= float64(math.MaxInt64/(time.Millisecond/time.Microsecond)) {
		_, err := tx.Exec(ctx, `UPDATE orders SET expires_at = 'infinity' WHERE id = ANY($1::bigint[])`, orders)
		return err
	}
	_, err := tx.Exec(ctx, `WITH stamp AS MATERIALIZED (SELECT clock_timestamp() AS at)
	UPDATE orders SET expires_at = CASE
		WHEN $2::double precision >= 1000 *
			(extract(epoch FROM '294276-12-31 23:59:59.999999+00'::timestamptz) - extract(epoch FROM stamp.at))
		THEN 'infinity'::timestamptz
		ELSE stamp.at + $2::double precision * interval '1 millisecond'
	END FROM stamp WHERE id = ANY($1::bigint[])`, orders, window)
	return err
}
