package flashsale

import (
	"context"
	"encoding/json"
	"fmt"

	"github.com/jackc/pgx/v5"
)

type Layout string

const (
	LayoutRow     Layout = "row"
	LayoutUnits   Layout = "units"
	LayoutBuckets Layout = "buckets"
	LayoutKV      Layout = "kv"
)

// StockLayout follows the checkout's stock link, including a pooler's upstream store.
func StockLayout(d Design) (Layout, int) {
	checkouts := d.IDsOfKind("checkout")
	if len(checkouts) == 0 {
		return LayoutRow, 0
	}
	var target string
	for _, link := range d.Links {
		if link.From == checkouts[0] && link.Role == "stock_store" {
			target = link.To
			break
		}
	}
	for _, link := range d.Links {
		if link.From == target && link.Role == "upstream" {
			target = link.To
			break
		}
	}
	for _, box := range d.Boxes {
		if box.ID != target {
			continue
		}
		if box.Kind == "cache_kv" {
			return LayoutKV, 0
		}
		var fields struct {
			Strategy struct {
				Kind    string `json:"kind"`
				Buckets int    `json:"buckets"`
			} `json:"strategy"`
		}
		if err := json.Unmarshal(box.Raw, &fields); err == nil {
			switch fields.Strategy.Kind {
			case "row_per_unit":
				return LayoutUnits, 0
			case "bucketed":
				return LayoutBuckets, fields.Strategy.Buckets
			}
		}
		break
	}
	return LayoutRow, 0
}

func seedLayout(ctx context.Context, tx pgx.Tx, layout Layout, buckets int, sku string, stock int64) error {
	switch layout {
	case LayoutUnits:
		_, err := tx.Exec(ctx, `INSERT INTO units(sku,id,status)
SELECT $1, id, 'free' FROM generate_series(0::bigint, $2::bigint - 1) AS slots(id)`, sku, stock)
		return err
	case LayoutBuckets:
		_, err := tx.Exec(ctx, `INSERT INTO stock_buckets(sku,bucket,stock)
SELECT $1, id, $2::bigint / $3 + CASE WHEN id < $2::bigint % $3 THEN 1 ELSE 0 END
FROM generate_series(0, $3::integer - 1) AS slots(id)`, sku, stock, buckets)
		return err
	case LayoutRow, LayoutKV:
		return nil
	default:
		return fmt.Errorf("unknown stock layout %q", layout)
	}
}

func stockRows(layout Layout) (string, error) {
	switch layout {
	case LayoutRow, LayoutKV:
		return "SELECT id, stock_initial, stock FROM skus ORDER BY id", nil
	case LayoutUnits:
		return `SELECT s.id, s.stock_initial, count(u.id) FROM skus s
LEFT JOIN units u ON u.sku = s.id AND u.status = 'free' GROUP BY s.id ORDER BY s.id`, nil
	case LayoutBuckets:
		return `SELECT s.id, s.stock_initial, COALESCE(sum(b.stock), 0)::bigint FROM skus s
LEFT JOIN stock_buckets b ON b.sku = s.id GROUP BY s.id ORDER BY s.id`, nil
	default:
		return "", fmt.Errorf("unknown stock layout %q", layout)
	}
}

func StockLevels(ctx context.Context, conn *pgx.Conn, layout Layout) (map[string]int64, error) {
	query, err := stockRows(layout)
	if err != nil {
		return nil, err
	}
	rows, err := conn.Query(ctx, query)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	levels := map[string]int64{}
	for rows.Next() {
		var id string
		var available int64
		if err := rows.Scan(&id, nil, &available); err != nil {
			return nil, err
		}
		levels[id] = available
	}
	return levels, rows.Err()
}
