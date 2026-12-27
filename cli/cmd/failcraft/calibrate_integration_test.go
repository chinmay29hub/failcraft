//go:build integration

package main

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"io/fs"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/jackc/pgx/v5"

	"github.com/chinmay29hub/failcraft/cli/internal/calibrate"
	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
	realrun "github.com/chinmay29hub/failcraft/cli/internal/run"
	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

func calibrationDB(t *testing.T, a *app, home string) *pgx.Conn {
	t.Helper()
	st, err := stack.LoadState(home, "flashsale")
	if err != nil {
		t.Fatal(err)
	}
	cs, err := a.docker.In(stack.Dir(home, "flashsale")).ComposePs(t.Context(), st.Project)
	if err != nil {
		t.Fatal(err)
	}
	hp := stack.Endpoints(cs)["pg"][postgresPort]
	return pgConnect(t, flashsale.SuperDSN(hp, st.Secrets.PGSuper))
}

func TestCalibrateOnStack(t *testing.T) {
	a, out, errOut, home := upPreset04(t)
	path := filepath.Join(home, "p.json")
	if code := run([]string{"calibrate", "flashsale", "--quick", "--out", path, "--name", "Benchmark lab"}, a); code != 0 {
		t.Fatalf("exit %d, stdout:\n%s\nstderr:\n%s", code, out, errOut)
	}
	root, err := os.OpenRoot(home)
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = root.Close() }()
	data, err := root.ReadFile("p.json")
	if err != nil {
		t.Fatal(err)
	}
	p, err := calibrate.Parse(data)
	if err != nil || p.Source != "calibrated" || p.Name != "Benchmark lab" {
		t.Fatalf("profile = %+v, err %v", p, err)
	}
	stored, err := root.ReadFile("profiles/" + p.ID + ".json")
	if err != nil || !bytes.Equal(stored, data) {
		t.Fatalf("--out and saved profile differ, error %v", err)
	}
	info, err := root.Stat("p.json")
	if err != nil || info.Mode().Perm() != 0o600 {
		t.Fatalf("export profile info = %v, err %v", info, err)
	}
	profiles, err := calibrate.List(home)
	if err != nil || len(profiles) != 1 || profiles[0].ID != p.ID {
		t.Fatalf("profiles = %+v, err %v", profiles, err)
	}
	metrics := make([]string, 0, len(p.Measurements))
	for _, m := range p.Measurements {
		metrics = append(metrics, m.Metric)
	}
	if want := []string{"stmt_ns", "commit_ns", "conditional_update_ns", "conditional_update_ns", "conditional_update_ns", "lock_hold_ns", "overhead_ns"}; !slices.Equal(metrics, want) {
		t.Fatalf("measurement order = %v, want %v", metrics, want)
	}
	var stmt struct {
		Median uint64 `json:"median_ns"`
		NS     uint64 `json:"ns"`
	}
	if err := json.Unmarshal(p.Components[0].StmtTime, &stmt); err != nil {
		t.Fatal(err)
	}
	if value := max(stmt.Median, stmt.NS); value < 10_000 || value > 50_000_000 {
		t.Fatalf("statement median = %d ns", value)
	}
	if strings.Count(errOut.String(), "bench ") != 7 || !strings.Contains(out.String(), "profile saved: "+p.ID) {
		t.Fatalf("unexpected stdout:\n%s\nstderr:\n%s", out, errOut)
	}
}

func TestCalibrateCancelLeavesNothing(t *testing.T) {
	a, _, errOut, home := upPreset04(t)
	db := calibrationDB(t, a, home)
	pgExec(t, db, `CREATE FUNCTION test_calibration_hold() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF NEW.id = '__calibrate__' AND NEW.stock < OLD.stock THEN PERFORM pg_sleep(3); END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER test_calibration_hold BEFORE UPDATE ON skus FOR EACH ROW EXECUTE FUNCTION test_calibration_hold()`)
	ctx, cancel := context.WithTimeout(t.Context(), 30*time.Second)
	defer cancel()
	path := filepath.Join(home, "cancelled.json")
	cmd := newRootCmd(a)
	cmd.SetArgs([]string{"calibrate", "--quick", "--out", path})
	done := make(chan error, 1)
	go func() { done <- cmd.ExecuteContext(ctx) }()

	tick := time.NewTicker(10 * time.Millisecond)
	defer tick.Stop()
	for {
		var blocked bool
		if err := db.QueryRow(ctx, `SELECT EXISTS (
			SELECT 1 FROM pg_stat_activity WHERE application_name = 'failcraft-calibrate'
			AND wait_event = 'PgSleep' AND query LIKE 'UPDATE skus SET stock = stock - 1%')`).Scan(&blocked); err != nil {
			cancel()
			t.Fatalf("observe conditional update: %v; calibration: %v", err, <-done)
		}
		if blocked {
			cancel()
			break
		}
		select {
		case err := <-done:
			t.Fatalf("calibration exited before a conditional update: %v\n%s", err, errOut)
		case <-ctx.Done():
			t.Fatalf("no in-flight conditional update observed; calibration: %v", <-done)
		case <-tick.C:
		}
	}
	if err := <-done; err == nil {
		t.Fatal("cancelled calibration succeeded")
	}
	if _, err := os.Stat(path); !errors.Is(err, fs.ErrNotExist) {
		t.Fatalf("cancelled export file stat = %v", err)
	}
	if list, err := calibrate.List(home); err != nil || len(list) != 0 {
		t.Fatalf("cancelled profiles = %v, %v", list, err)
	}
	assertNoCalibrationSKU(t, db)
	var acquired bool
	if err := db.QueryRow(t.Context(), "SELECT pg_try_advisory_lock($1)", realrun.AdvisoryLockID).Scan(&acquired); err != nil || !acquired {
		t.Fatalf("lock after cancellation = %v, %v", acquired, err)
	}
	pgExec(t, db, "SELECT pg_advisory_unlock_all()")
}

func TestCalibrateRefusesDuringRun(t *testing.T) {
	a, _, errOut, home := upPreset04(t)
	db := calibrationDB(t, a, home)
	pgExec(t, db, "SELECT pg_advisory_lock(727274)")
	if code := run([]string{"calibrate", "--quick"}, a); code != 1 ||
		!strings.Contains(errOut.String(), "a run is in progress on this stack: calibrate after it finishes") {
		t.Fatalf("exit %d, stderr:\n%s", code, errOut)
	}
	assertNoCalibrationSKU(t, db)
}

func TestRunAfterCalibrateStartsClean(t *testing.T) {
	a, out, errOut, home := upPreset04(t)
	if code := run([]string{"calibrate", "--quick"}, a); code != 0 {
		t.Fatalf("calibrate exit %d, stderr:\n%s", code, errOut)
	}
	rf := runJSON(t, a, out, errOut)
	found := false
	for _, c := range rf.Summary.SimSummary.Checks {
		if c.ID == "oversold" {
			found = c.Status == "pass"
		}
	}
	if !found {
		t.Fatalf("missing passing oversold check: %v", rf.Summary.SimSummary.Checks)
	}
	assertNoCalibrationSKU(t, calibrationDB(t, a, home))
}

func assertNoCalibrationSKU(t *testing.T, db *pgx.Conn) {
	t.Helper()
	var count int
	if err := db.QueryRow(t.Context(), "SELECT COUNT(*) FROM skus WHERE id = '__calibrate__'").Scan(&count); err != nil || count != 0 {
		t.Fatalf("calibration rows = %d, %v", count, err)
	}
}
