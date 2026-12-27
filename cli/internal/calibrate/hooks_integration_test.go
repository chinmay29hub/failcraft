//go:build integration

package calibrate

import (
	"context"
	"errors"
	"testing"

	realrun "github.com/chinmay29hub/failcraft/cli/internal/run"
)

func TestStatementMeasures(t *testing.T) {
	pool, _ := scratch(t)
	m, err := Statement(t.Context(), pool, 4, 200)
	if err != nil {
		t.Fatal(err)
	}
	assertMeasured(t, m, "stmt_ns", pool)
}

func TestCommitMeasures(t *testing.T) {
	pool, _ := scratch(t)
	m, err := Commit(t.Context(), pool, 4, 200)
	if err != nil {
		t.Fatal(err)
	}
	assertMeasured(t, m, "commit_ns", pool)
}

func TestWithStackLockRefusesDuringRun(t *testing.T) {
	pool, _ := scratch(t)
	ctx := t.Context()
	holder, err := pool.Acquire(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer holder.Release()
	if _, err := holder.Exec(ctx, "SELECT pg_advisory_lock($1)", realrun.AdvisoryLockID); err != nil {
		t.Fatal(err)
	}
	if _, err := Statement(ctx, pool, 1, 4); !errors.Is(err, realrun.ErrBusy) {
		t.Errorf("Statement error = %v, want ErrBusy", err)
	}
	if err := WithStackLock(ctx, pool, func(context.Context) error {
		t.Error("callback ran while the lock was held")
		return nil
	}); !errors.Is(err, realrun.ErrBusy) {
		t.Errorf("WithStackLock error = %v, want ErrBusy", err)
	}
	if _, err := holder.Exec(ctx, "SELECT pg_advisory_unlock($1)", realrun.AdvisoryLockID); err != nil {
		t.Fatal(err)
	}

	cancelled, cancel := context.WithCancel(ctx)
	defer cancel()
	workErr := errors.New("benchmark ended")
	if err := WithStackLock(cancelled, pool, func(context.Context) error {
		cancel()
		return workErr
	}); !errors.Is(err, workErr) {
		t.Fatalf("callback error = %v, want %v", err, workErr)
	}
	var acquired bool
	if err := holder.QueryRow(ctx, "SELECT pg_try_advisory_lock($1)", realrun.AdvisoryLockID).Scan(&acquired); err != nil || !acquired {
		t.Fatalf("acquire from a different session after cancellation = %v, %v", acquired, err)
	}
	if _, err := holder.Exec(ctx, "SELECT pg_advisory_unlock($1)", realrun.AdvisoryLockID); err != nil {
		t.Fatal(err)
	}
}
