package flashsale

import (
	"context"
	"errors"
	"strings"

	"github.com/jackc/pgx/v5"
)

// PgBouncerAdmin uses the application's credentials and scope on the pooler console.
type PgBouncerAdmin struct {
	DSN string
}

func (p *PgBouncerAdmin) Pools(ctx context.Context) (server, client int, err error) {
	cfg, err := pgx.ParseConfig(p.DSN)
	if err != nil {
		return 0, 0, errors.New("invalid PgBouncer admin configuration")
	}
	db := cfg.Database
	cfg.Database = "pgbouncer"
	cfg.DefaultQueryExecMode = pgx.QueryExecModeSimpleProtocol
	conn, err := pgx.ConnectConfig(ctx, cfg)
	if err != nil {
		return 0, 0, err
	}
	defer func() { _ = conn.Close(context.WithoutCancel(ctx)) }()
	rows, err := conn.Query(ctx, "SHOW POOLS")
	if err != nil {
		return 0, 0, err
	}
	defer rows.Close()
	fields := rows.FieldDescriptions()
	counters := make([]int, len(fields))
	dest := make([]any, len(fields))
	var database string
	for i, field := range fields {
		switch {
		case field.Name == "database":
			dest[i] = &database
		case strings.HasPrefix(field.Name, "sv_"), strings.HasPrefix(field.Name, "cl_"):
			dest[i] = &counters[i]
		}
	}
	for rows.Next() {
		if err := rows.Scan(dest...); err != nil {
			return 0, 0, err
		}
		if database != db {
			continue
		}
		for i, field := range fields {
			switch {
			case strings.HasPrefix(field.Name, "sv_"):
				server += counters[i]
			case strings.HasPrefix(field.Name, "cl_"):
				client += counters[i]
			}
		}
	}
	return server, client, rows.Err()
}
