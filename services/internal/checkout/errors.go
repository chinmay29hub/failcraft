package checkout

import (
	"context"
	"errors"

	"github.com/go-sql-driver/mysql"
	"github.com/jackc/pgx/v5/pgconn"
)

// errConflict is an optimistic write that found the version changed (0 rows).
var errConflict = errors.New("optimistic version conflict")

// codeOf maps a DB error onto a result code: the model's codes (40001, timeout, too_many_clients,
// unique_violation), conflict for errConflict, else internal.
func codeOf(err error) string {
	var pg *pgconn.PgError
	var my *mysql.MySQLError
	switch {
	case errors.As(err, &my):
		switch my.Number {
		case 1213:
			return "deadlock"
		case 1205:
			return "lock_wait_timeout"
		case 1062:
			return "unique_violation"
		case 1040:
			return "too_many_clients"
		case 3024: // max_execution_time exceeded
			return "timeout"
		}
	case errors.Is(err, errConflict):
		return "conflict"
	case errors.As(err, &pg):
		switch pg.Code {
		case "40001", "40P01": // serialization failure, deadlock
			return "40001"
		case "53300":
			return "too_many_clients"
		case "23505":
			return "unique_violation"
		case "57014": // query cancelled
			return "timeout"
		}
	case errors.Is(err, context.DeadlineExceeded):
		return "timeout"
	}
	return "internal"
}
