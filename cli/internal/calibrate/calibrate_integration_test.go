//go:build integration

package calibrate

import (
	"context"
	"errors"
	"net/url"
	"testing"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"

	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
	realrun "github.com/chinmay29hub/failcraft/cli/internal/run"
	"github.com/chinmay29hub/failcraft/cli/internal/testpg"
)

// scratch starts a server, migrates the own schema into a scratch database, seeds two skus and returns a pool
// scoped to that schema plus a superuser connection to the database.
func scratch(t *testing.T) (*pgxpool.Pool, *pgx.Conn) {
	t.Helper()
	ctx := t.Context()
	superDSN := testpg.Start(t)
	su, err := pgx.Connect(ctx, superDSN)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = su.Close(context.Background()) })
	if _, err := su.Exec(ctx, "CREATE DATABASE scratch"); err != nil {
		t.Fatal(err)
	}
	u, err := url.Parse(superDSN)
	if err != nil {
		t.Fatal(err)
	}
	u.Path = "/scratch"
	o, err := flashsale.ParseOwnPostgres(ctx, u.String(), flashsale.SystemLookup)
	if err != nil {
		t.Fatal(err)
	}
	if err := flashsale.MigrateOwn(ctx, o); err != nil {
		t.Fatal(err)
	}
	cc, err := o.ConnConfig("failcraft-calibrate")
	if err != nil {
		t.Fatal(err)
	}
	cfg, err := pgxpool.ParseConfig(u.String())
	if err != nil {
		t.Fatal(err)
	}
	cfg.ConnConfig, cfg.MaxConns = cc, 8
	pool, err := pgxpool.NewWithConfig(ctx, cfg)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(pool.Close)
	if _, err := pool.Exec(ctx, "INSERT INTO skus (id, stock, stock_initial) VALUES ('a', 5, 9), ('b', 7, 7)"); err != nil {
		t.Fatal(err)
	}
	return pool, su
}

func assertMeasured(t *testing.T, m Measurement, metric string, pool *pgxpool.Pool) {
	t.Helper()
	l := m.Latency
	if m.Component != "postgres" || m.Metric != metric || m.Concurrency != 4 {
		t.Errorf("measurement = %+v", m)
	}
	if l.Count != 200 || l.P50Ns == 0 || l.P50Ns > l.P99Ns || l.P99Ns > l.MaxNs || m.OpsPerSec <= 0 {
		t.Errorf("latency = %+v, ops/s %v", l, m.OpsPerSec)
	}
	var n int
	if err := pool.QueryRow(t.Context(), "SELECT count(*) FROM skus WHERE id = '__calibrate__'").Scan(&n); err != nil || n != 0 {
		t.Errorf("__calibrate__ rows = %d, %v", n, err)
	}
	var a, b int64
	if err := pool.QueryRow(t.Context(), "SELECT (SELECT stock FROM skus WHERE id = 'a'), (SELECT stock FROM skus WHERE id = 'b')").Scan(&a, &b); err != nil || a != 5 || b != 7 {
		t.Errorf("other skus = %d, %d, %v", a, b, err)
	}
	var locked bool
	if err := pool.QueryRow(t.Context(), "SELECT pg_try_advisory_lock($1)", realrun.AdvisoryLockID).Scan(&locked); err != nil || !locked {
		t.Errorf("the advisory lock was not released: %v, %v", locked, err)
	}
	_, _ = pool.Exec(t.Context(), "SELECT pg_advisory_unlock_all()") // may run on another connection; harmless
}

func TestConditionalUpdateMeasures(t *testing.T) {
	pool, _ := scratch(t)
	m, err := ConditionalUpdate(t.Context(), pool, 4, 200)
	if err != nil {
		t.Fatal(err)
	}
	assertMeasured(t, m, "conditional_update_ns", pool)
}

func TestLockHoldMeasures(t *testing.T) {
	pool, _ := scratch(t)
	m, err := LockHold(t.Context(), pool, 4, 200)
	if err != nil {
		t.Fatal(err)
	}
	assertMeasured(t, m, "lock_hold_ns", pool)
}

func TestBenchRefusesDuringRun(t *testing.T) {
	pool, _ := scratch(t)
	holder, err := pool.Acquire(t.Context())
	if err != nil {
		t.Fatal(err)
	}
	defer holder.Release()
	if _, err := holder.Exec(t.Context(), "SELECT pg_advisory_lock($1)", realrun.AdvisoryLockID); err != nil {
		t.Fatal(err)
	}
	if _, err := ConditionalUpdate(t.Context(), pool, 2, 10); !errors.Is(err, realrun.ErrBusy) {
		t.Errorf("ConditionalUpdate err = %v, want ErrBusy", err)
	}
	if _, err := LockHold(t.Context(), pool, 2, 10); !errors.Is(err, realrun.ErrBusy) {
		t.Errorf("LockHold err = %v, want ErrBusy", err)
	}
}
