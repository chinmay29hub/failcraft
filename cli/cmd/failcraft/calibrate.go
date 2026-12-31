package main

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io/fs"
	"os"
	"os/signal"
	"path/filepath"
	"strings"
	"syscall"
	"text/tabwriter"
	"time"

	"github.com/jackc/pgx/v5/pgxpool"
	"github.com/spf13/cobra"

	"github.com/chinmay29hub/failcraft/cli/internal/calibrate"
	"github.com/chinmay29hub/failcraft/cli/internal/engine"
	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
	realrun "github.com/chinmay29hub/failcraft/cli/internal/run"
	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

func newCalibrateCmd(a *app) *cobra.Command {
	var quick bool
	var out, name string
	cmd := &cobra.Command{
		Use:   "calibrate [sim]",
		Short: "Measure a running stack and save a calibration profile",
		Args:  cobra.MaximumNArgs(1),
		RunE: func(cmd *cobra.Command, args []string) error {
			if len(args) > 0 && args[0] != flashsale.SimID {
				return fmt.Errorf("unknown sim %q: only %q runs for real", args[0], flashsale.SimID)
			}
			if name == "auto" || name == "published" || strings.HasSuffix(name, ".json") {
				return exitError{code: 2, err: fmt.Errorf("--name %q: run --profile reads that as a keyword or a file, so pick another name", name)}
			}
			if quick {
				_, _ = fmt.Fprintln(a.errOut, "warning: --quick measures fewer samples; its predictions can be worse than the published defaults. Compare with --profile published, or calibrate without --quick.")
			}
			ctx, stop := signal.NotifyContext(cmd.Context(), os.Interrupt, syscall.SIGTERM)
			defer stop()
			return a.calibrateStack(ctx, quick, out, name)
		},
	}
	cmd.Flags().BoolVar(&quick, "quick", false, "measure with fewer samples (faster, but its predictions can be worse than the published defaults)")
	cmd.Flags().StringVar(&out, "out", "", "also write the profile to this file")
	cmd.Flags().StringVar(&name, "name", "", "name for the calibration profile")
	return cmd
}

func (a *app) calibrateStack(ctx context.Context, quick bool, out, name string) error {
	home, err := stack.Home()
	if err != nil {
		return err
	}
	st, err := stack.LoadState(home, flashsale.SimID)
	if errors.Is(err, stack.ErrNoStack) {
		return errors.New("no stack is up: run `failcraft up flashsale` first; calibrate measures that stack's Postgres and fakepay")
	}
	if err != nil {
		return err
	}
	if st.Target == "k8s" {
		return errors.New("calibration measures a Docker or own-Postgres stack; Kubernetes is not supported")
	}

	deps, _, closeDB, err := a.stackDeps(ctx, flashsale.SimID)
	if err != nil {
		return err
	}
	if deps.DB == nil { // a MySQL stack: the benchmarks speak the Postgres protocol only
		closeDB()
		return exitError{code: 2, err: errors.New("calibration measures Postgres, and this stack's database is MySQL: run with --profile published")}
	}
	pool, err := openCalibrationPool(ctx, deps)
	closeDB()
	if err != nil {
		return err
	}
	defer pool.Close()
	ms, err := a.measureCalibration(ctx, deps, pool, quick)
	if errors.Is(err, realrun.ErrBusy) {
		return errors.New("a run is in progress on this stack: calibrate after it finishes")
	}
	if err != nil {
		return err
	}
	p, err := calibrate.Build(ms, deps.Env, time.Now(), name)
	if err != nil {
		return err
	}
	if err := ctx.Err(); err != nil {
		return err
	}
	path, err := saveCalibration(home, out, p)
	if err != nil {
		return err
	}
	return a.printCalibration(p, path)
}

func openCalibrationPool(ctx context.Context, deps realrun.Deps) (*pgxpool.Pool, error) {
	if err := deps.Drain(ctx); err != nil {
		return nil, fmt.Errorf("drain before calibration: %w", err)
	}
	cfg, err := pgxpool.ParseConfig("")
	if err != nil {
		return nil, err
	}
	cfg.ConnConfig = deps.DB.Config().Copy()
	cfg.ConnConfig.RuntimeParams["application_name"] = "failcraft-calibrate"
	cfg.MaxConns = 34
	return pgxpool.NewWithConfig(ctx, cfg)
}

func (a *app) measureCalibration(ctx context.Context, deps realrun.Deps, pool *pgxpool.Pool, quick bool) ([]calibrate.Measurement, error) {
	hops := calibrate.LBHops(deps.Design)
	if hops == 0 {
		_, _ = fmt.Fprintln(a.errOut, "warning: no load balancer leads straight to the checkout (or the design has a gateway or service mesh), so the HTTP hop time is not measured; the profile keeps the 1 ms default")
	}
	warmups, runs := calibrate.Plan(quick, deps.Endpoints.Fakepay != "", hops > 0)
	for _, step := range warmups {
		if _, err := calibrationStep(ctx, deps, pool, step, hops); err != nil {
			return nil, fmt.Errorf("warm up %s: %w", step.Name, err)
		}
	}
	ms := make([]calibrate.Measurement, 0, len(runs))
	for _, step := range runs {
		m, err := calibrationStep(ctx, deps, pool, step, hops)
		if err != nil {
			return nil, fmt.Errorf("bench %s c=%d: %w", step.Name, step.Concurrency, err)
		}
		// The benchmark histograms are capped at 60 seconds.
		p50, p99 := time.Duration(m.Latency.P50Ns), time.Duration(m.Latency.P99Ns) //nolint:gosec // bounded by the histogram
		_, _ = fmt.Fprintf(a.errOut, "bench %s c=%d n=%d  p50 %s  p99 %s  %.1f ops/s\n",
			step.Name, step.Concurrency, step.Ops, p50, p99, m.OpsPerSec)
		ms = append(ms, m)
	}
	return ms, nil
}

func calibrationStep(ctx context.Context, deps realrun.Deps, pool *pgxpool.Pool, step calibrate.Step, hops int) (calibrate.Measurement, error) {
	switch step.Name {
	case "stmt":
		return calibrate.Statement(ctx, pool, step.Concurrency, step.Ops)
	case "commit":
		return calibrate.Commit(ctx, pool, step.Concurrency, step.Ops)
	case "conditional_update":
		return calibrate.ConditionalUpdate(ctx, pool, step.Concurrency, step.Ops)
	case "lock_hold":
		return calibrate.LockHold(ctx, pool, step.Concurrency, step.Ops)
	case "fakepay_overhead":
		var m calibrate.Measurement
		err := calibrate.WithStackLock(ctx, pool, func(ctx context.Context) error {
			var err error
			m, err = calibrate.FakepayOverhead(ctx, deps.HTTP, deps.Endpoints.Fakepay, step.Ops)
			return err
		})
		return m, err
	case "http_hop":
		var m calibrate.Measurement
		err := calibrate.WithStackLock(ctx, pool, func(ctx context.Context) error {
			var err error
			m, err = calibrate.HTTPHop(ctx, deps.HTTP, deps.Endpoints.LB, hops, step.Ops)
			return err
		})
		return m, err
	default:
		return calibrate.Measurement{}, fmt.Errorf("unknown calibration step %q", step.Name)
	}
}

func saveCalibration(home, out string, p engine.Profile) (string, error) {
	if out == "" {
		return calibrate.Save(home, p)
	}
	info, err := os.Lstat(out)
	if err != nil && !errors.Is(err, fs.ErrNotExist) {
		return "", err
	}
	if info != nil && info.IsDir() {
		return "", fmt.Errorf("calibration output %q is a directory", out)
	}
	data, err := json.MarshalIndent(p, "", "  ")
	if err != nil {
		return "", err
	}
	f, err := os.CreateTemp(filepath.Dir(out), ".calibration-*.json")
	if err != nil {
		return "", err
	}
	defer func() { _ = os.Remove(f.Name()) }()
	_, err = f.Write(append(data, '\n'))
	if err == nil {
		err = f.Sync()
	}
	if err := errors.Join(err, f.Close()); err != nil {
		return "", err
	}
	path, err := calibrate.Save(home, p)
	if err != nil {
		return "", err
	}
	if err := os.Rename(f.Name(), out); err != nil {
		return "", fmt.Errorf("profile saved to %s; write --out: %w", path, err)
	}
	return path, nil
}

func (a *app) printCalibration(p engine.Profile, path string) error {
	if len(p.Components) == 0 {
		return fmt.Errorf("calibration profile %q has no components to report", p.ID)
	}
	pg := p.Components[0]
	table := tabwriter.NewWriter(a.out, 0, 4, 2, ' ', 0)
	_, _ = fmt.Fprintf(table, "PARAM\tVALUE\nstmt_time\t%s\ncommit_time\t%s\n", pg.StmtTime, pg.CommitTime)
	if pg.CPUCoresCap != nil {
		_, _ = fmt.Fprintf(table, "cpu_cores_cap\t%d\n", *pg.CPUCoresCap)
	} else {
		_, _ = fmt.Fprintln(table, "cpu_cores_cap\tnone")
	}
	if p.HTTPHopNS != nil {
		_, _ = fmt.Fprintf(table, "http_hop\t%s\n", time.Duration(*p.HTTPHopNS)) //nolint:gosec // at most 1 s (Validate)
	}
	if err := table.Flush(); err != nil {
		return err
	}
	_, err := fmt.Fprintf(a.out, "profile saved: %s\n  file: %s\n  use it: failcraft run --profile %s, or import the file in the workspace's Calibration tab\n", p.ID, path, p.ID)
	return err
}
