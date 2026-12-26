package flashsale

import (
	"context"
	"database/sql"
	"fmt"

	"github.com/go-sql-driver/mysql"
)

// ProxySQLPoller reads ProxySQL's backend pool through its admin console.
type ProxySQLPoller struct {
	Box      string                                     // the pooler box
	ConnUsed func(ctx context.Context) ([]int64, error) // stats_mysql_connection_pool.ConnUsed, one per backend
}

// NewProxySQLPoller connects to the admin console at hostport as radmin.
func NewProxySQLPoller(box, hostport, password string) *ProxySQLPoller {
	c := mysql.NewConfig()
	c.User, c.Passwd, c.Net, c.Addr = "radmin", password, "tcp", hostport
	db, err := sql.Open("mysql", c.FormatDSN()) // lazy: the first poll connects
	return &ProxySQLPoller{Box: box, ConnUsed: func(ctx context.Context) ([]int64, error) {
		if err != nil {
			return nil, err
		}
		rows, err := db.QueryContext(ctx, "SELECT ConnUsed FROM stats_mysql_connection_pool")
		if err != nil {
			return nil, fmt.Errorf("proxysql admin: %w", err)
		}
		defer func() { _ = rows.Close() }()
		var out []int64
		for rows.Next() {
			var n int64
			if err := rows.Scan(&n); err != nil {
				return nil, fmt.Errorf("proxysql admin: %w", err)
			}
			out = append(out, n)
		}
		return out, rows.Err()
	}}
}

// Gauges is backend_connections{box}: the connections ProxySQL holds open to the store for the clients, summed over backends.
func (p *ProxySQLPoller) Gauges(ctx context.Context) (map[string]float64, error) {
	used, err := p.ConnUsed(ctx)
	if err != nil {
		return nil, err
	}
	var sum int64
	for _, n := range used {
		sum += n
	}
	return map[string]float64{MetricID("backend_connections", "box", p.Box): float64(sum)}, nil
}
