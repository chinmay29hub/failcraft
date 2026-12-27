package calibrate

import (
	"errors"
	"fmt"
	"slices"
	"strings"
	"time"

	"github.com/chinmay29hub/failcraft/cli/internal/engine"
)

type Step struct {
	Name        string
	Concurrency int
	Ops         int
}

// Plan returns one discarded warm-up per benchmark followed by the measured steps.
func Plan(quick, withFakepay bool) (warmups, runs []Step) {
	warmOps, fitOps, sampleOps := 100, 2000, 1000
	concurrencies := []int{1, 2, 4, 8, 16, 32}
	if quick {
		warmOps, fitOps, sampleOps = 20, 200, 200
		concurrencies = []int{1, 8, 32}
	}

	warmups = []Step{{"stmt", 1, warmOps}, {"commit", 1, warmOps}, {"conditional_update", 1, warmOps}, {"lock_hold", 1, warmOps}}
	runs = []Step{{"stmt", 1, fitOps}, {"commit", 1, fitOps}}
	for _, concurrency := range concurrencies {
		runs = append(runs, Step{"conditional_update", concurrency, sampleOps})
	}
	runs = append(runs, Step{"lock_hold", 1, sampleOps})
	if withFakepay {
		warmups = append(warmups, Step{"fakepay_overhead", 1, warmOps})
		runs = append(runs, Step{"fakepay_overhead", 1, sampleOps})
	}
	return warmups, runs
}

// Build turns a completed measurement series into a reusable profile.
func Build(ms []Measurement, env engine.Environment, now time.Time, name string) (engine.Profile, error) {
	var stmt, commit *Measurement
	for i := range ms {
		m := &ms[i]
		if m.Concurrency != 1 {
			continue
		}
		switch m.Metric {
		case "stmt_ns":
			if stmt == nil {
				stmt = m
			}
		case "commit_ns":
			if commit == nil {
				commit = m
			}
		}
	}
	if stmt == nil || commit == nil {
		return engine.Profile{}, errors.New("profile needs the stmt_ns and commit_ns measurements")
	}
	stmtTime, err := FitLogNormal(stmt.Latency)
	if err != nil {
		return engine.Profile{}, fmt.Errorf("fit stmt_ns: %w", err)
	}
	commitTime, err := FitLogNormal(commit.Latency)
	if err != nil {
		return engine.Profile{}, fmt.Errorf("fit commit_ns: %w", err)
	}

	now = now.UTC()
	date := now.Format(time.DateOnly)
	if name == "" {
		if env.OwnPostgres != "" {
			name = fmt.Sprintf("Calibrated on Postgres %s, %s/%s, %s", env.OwnPostgres, env.HostOS, env.HostArch, date)
		} else {
			name = fmt.Sprintf("Calibrated on %s/%s, %d CPUs, %s", env.HostOS, env.HostArch, env.DockerCPUs, date)
		}
	}
	component := engine.ComponentProfile{
		Kind: "postgres", StmtTime: stmtTime, CommitTime: commitTime,
		Method: fmt.Sprintf("CLI calibration hooks against the stack's Postgres; log-normal fit from p50 and p99 (stmt c=1 n=%d, commit c=1 n=%d)", stmt.Latency.Count, commit.Latency.Count),
	}
	if env.OwnPostgres == "" && env.DockerCPUs > 0 {
		cap := env.DockerCPUs
		component.CPUCoresCap = &cap
	}
	p := engine.Profile{
		SchemaVersion: 1, Sim: "flashsale", ID: "cal-" + strings.ToLower(now.Format("20060102T150405Z")),
		Name: name, Source: "calibrated", Created: now.Format(time.RFC3339), Machine: &env,
		Components: []engine.ComponentProfile{component}, Measurements: slices.Clone(ms),
	}
	if err := Validate(p); err != nil {
		return engine.Profile{}, err
	}
	return p, nil
}
