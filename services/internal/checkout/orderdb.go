package checkout

import (
	"context"
	"database/sql"
	"errors"
	"net/url"

	"github.com/go-sql-driver/mysql"
	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"
)

// errNoRow is a lookup that found nothing, whichever driver asked.
var errNoRow = errors.New("no rows")

// sideDB is what the server itself asks the database (idempotency keys, order status, refund ids, health):
// everything outside the stock strategy, in the dialect of the store.
type sideDB interface {
	claim(ctx context.Context, key string) (bool, error)
	peek(ctx context.Context, key string) (status string, httpStatus int, body []byte, err error)
	done(ctx context.Context, key string, httpStatus int, body []byte) error
	forget(ctx context.Context, key string) error
	orderStatus(ctx context.Context, order uint64) (string, error)
	setRefund(ctx context.Context, order uint64, payID string) error
	ping(ctx context.Context) error
	close()
}

type pgSide struct{ pool *pgxpool.Pool }

func (p pgSide) claim(ctx context.Context, key string) (bool, error) {
	tag, err := p.pool.Exec(ctx, sqlClaim, key)
	return tag.RowsAffected() == 1, err
}

func (p pgSide) peek(ctx context.Context, key string) (st string, status int, body []byte, err error) {
	err = p.pool.QueryRow(ctx, sqlPeek, key).Scan(&st, &status, &body)
	if errors.Is(err, pgx.ErrNoRows) {
		err = errNoRow
	}
	return st, status, body, err
}

func (p pgSide) done(ctx context.Context, key string, status int, body []byte) error {
	_, err := p.pool.Exec(ctx, sqlDone, key, status, body)
	return err
}

func (p pgSide) forget(ctx context.Context, key string) error {
	_, err := p.pool.Exec(ctx, sqlForget, key)
	return err
}

func (p pgSide) orderStatus(ctx context.Context, order uint64) (st string, err error) {
	err = p.pool.QueryRow(ctx, `SELECT status FROM orders WHERE id = $1`, order).Scan(&st)
	if errors.Is(err, pgx.ErrNoRows) {
		err = errNoRow
	}
	return st, err
}

func (p pgSide) setRefund(ctx context.Context, order uint64, payID string) error {
	_, err := p.pool.Exec(ctx, `UPDATE orders SET refund_id = $2 WHERE id = $1 AND status = 'cancelled'`, order, payID)
	return err
}

func (p pgSide) ping(ctx context.Context) error { return p.pool.Ping(ctx) }
func (p pgSide) close()                         { p.pool.Close() }

type mySide struct{ db *sql.DB }

func (m mySide) claim(ctx context.Context, key string) (bool, error) {
	res, err := m.db.ExecContext(ctx, "INSERT IGNORE INTO idempotency_keys (`key`, status) VALUES (?, 'in_flight')", key)
	if err != nil {
		return false, err
	}
	n, err := res.RowsAffected()
	return n == 1, err
}

func (m mySide) peek(ctx context.Context, key string) (st string, status int, body []byte, err error) {
	var code sql.NullInt64
	err = m.db.QueryRowContext(ctx, "SELECT status, http_status, body FROM idempotency_keys WHERE `key` = ?", key).Scan(&st, &code, &body)
	if errors.Is(err, sql.ErrNoRows) {
		err = errNoRow
	}
	return st, int(code.Int64), body, err
}

func (m mySide) done(ctx context.Context, key string, status int, body []byte) error {
	_, err := m.db.ExecContext(ctx, "UPDATE idempotency_keys SET status = 'done', http_status = ?, body = ? WHERE `key` = ?", status, string(body), key)
	return err
}

func (m mySide) forget(ctx context.Context, key string) error {
	_, err := m.db.ExecContext(ctx, "DELETE FROM idempotency_keys WHERE `key` = ?", key)
	return err
}

func (m mySide) orderStatus(ctx context.Context, order uint64) (st string, err error) {
	err = m.db.QueryRowContext(ctx, `SELECT status FROM orders WHERE id = ?`, order).Scan(&st)
	if errors.Is(err, sql.ErrNoRows) {
		err = errNoRow
	}
	return st, err
}

func (m mySide) setRefund(ctx context.Context, order uint64, payID string) error {
	_, err := m.db.ExecContext(ctx, `UPDATE orders SET refund_id = ? WHERE id = ? AND status = 'cancelled'`, payID, order)
	return err
}

func (m mySide) ping(ctx context.Context) error { return m.db.PingContext(ctx) }
func (m mySide) close()                         { _ = m.db.Close() }

// MySQLDSN turns FAILCRAFT_DSN (mysql://user:pw@host:port/db) into the driver's DSN: UTC session, parsed times.
func MySQLDSN(raw string) (string, error) {
	u, err := url.Parse(raw)
	if err != nil || u.Scheme != "mysql" || u.Host == "" {
		return "", errors.New("dsn: want mysql://user:password@host:port/database")
	}
	c := mysql.NewConfig()
	c.User = u.User.Username()
	c.Passwd, _ = u.User.Password()
	c.Net, c.Addr, c.DBName = "tcp", u.Host, u.Path[min(1, len(u.Path)):]
	c.ParseTime, c.Loc = true, nil
	c.Params = map[string]string{"time_zone": "'+00:00'"}
	for k, v := range u.Query() {
		c.Params[k] = v[0]
	}
	return c.FormatDSN(), nil
}
