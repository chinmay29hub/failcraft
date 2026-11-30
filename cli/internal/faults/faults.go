// Package faults injects the faults of a real run: network faults through Toxiproxy (latency, down) and
// container faults through Docker Compose (pause, kill, restart).
package faults

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"slices"
	"sort"
	"strings"
	"sync"
	"time"

	"github.com/chinmay29hub/failcraft/cli/internal/docker"
	"github.com/chinmay29hub/failcraft/cli/internal/engine"
	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
)

const (
	maxFaults     = 100
	maxFileBytes  = 1 << 20
	maxMS         = 24 * 60 * 60 * 1000 // a day; keeps at_ms and duration_ms far from overflowing time.Duration
	revertTimeout = 30 * time.Second
)

// Fault is one thing to break during a run (A11). Role names a link role of the design.
type Fault struct {
	AtMS       uint64 `json:"at_ms"`
	Role       string `json:"role"`                  // stock_store | payment_provider (P6a)
	Kind       string `json:"kind"`                  // latency | down (network, Toxiproxy) · pause | kill | restart (container, Docker)
	DurationMS uint64 `json:"duration_ms,omitempty"` // required > 0 for latency/down/pause; kill: 0 → start again at Cleanup
	LatencyMS  uint32 `json:"latency_ms,omitempty"`  // required > 0 for latency
	JitterMS   uint32 `json:"jitter_ms,omitempty"`
}

// Target is what a role's faults act on: the Toxiproxy proxies and the Compose services behind it.
type Target struct{ Proxies, Services []string }

// TargetsFor maps each real-mode role to the proxies and services of every link with that role. With ownStore
// the stock_store is the user's own Postgres: it keeps its proxies but has no container to act on.
func TargetsFor(d flashsale.Design, ownStore bool) map[string]Target {
	out := map[string]Target{}
	for _, l := range d.Links {
		if l.Role != "stock_store" && l.Role != "payment_provider" {
			continue
		}
		t := out[l.Role]
		if p := flashsale.ProxyName(l.Role, l.To); !slices.Contains(t.Proxies, p) {
			t.Proxies = append(t.Proxies, p)
		}
		if ownStore && l.Role == "stock_store" {
			out[l.Role] = t
			continue
		}
		if !slices.Contains(t.Services, l.To) {
			t.Services = append(t.Services, l.To)
		}
		out[l.Role] = t
	}
	for r, t := range out {
		slices.Sort(t.Proxies)
		slices.Sort(t.Services)
		out[r] = t
	}
	return out
}

// Load reads a fault list: a JSON array of at most 100 faults in a file of at most 1 MiB, unknown fields refused.
func Load(path string) ([]Fault, error) {
	f, err := os.Open(path) //nolint:gosec // the path is the user's own --faults argument
	if err != nil {
		return nil, err
	}
	defer func() { _ = f.Close() }()
	b, err := io.ReadAll(io.LimitReader(f, maxFileBytes+1))
	if err != nil {
		return nil, err
	}
	if len(b) > maxFileBytes {
		return nil, fmt.Errorf("faults file %s is larger than %d bytes", path, maxFileBytes)
	}
	dec := json.NewDecoder(bytes.NewReader(b))
	dec.DisallowUnknownFields()
	var fs []Fault
	if err := dec.Decode(&fs); err != nil {
		return nil, fmt.Errorf("faults file %s: %w", path, err)
	}
	if dec.Decode(&struct{}{}) != io.EOF {
		return nil, fmt.Errorf("faults file %s: unexpected data after the array", path)
	}
	if len(fs) > maxFaults {
		return nil, fmt.Errorf("faults file %s: at most %d faults, got %d", path, maxFaults, len(fs))
	}
	return fs, nil
}

// Validate checks every fault against the role targets of the design. Errors read "fault <i>: <reason>".
func Validate(fs []Fault, targets map[string]Target) error {
	if len(fs) > maxFaults {
		return fmt.Errorf("at most %d faults, got %d", maxFaults, len(fs))
	}
	for i, f := range fs {
		if err := validate(f, targets); err != nil {
			return fmt.Errorf("fault %d: %w", i, err)
		}
	}
	return nil
}

func validate(f Fault, targets map[string]Target) error {
	if t := targets[f.Role]; len(t.Proxies) == 0 && len(t.Services) == 0 {
		return fmt.Errorf("role %s has no real-mode target", f.Role)
	}
	switch f.Kind {
	case "pause", "kill", "restart":
		if len(targets[f.Role].Services) == 0 {
			return fmt.Errorf("kind %s needs a container; the %s is your own Postgres (use latency or down)", f.Kind, f.Role)
		}
	}
	needDuration := false
	switch f.Kind {
	case "latency":
		if f.LatencyMS == 0 {
			return errors.New("latency needs latency_ms > 0")
		}
		needDuration = true
	case "down", "pause":
		needDuration = true
	case "kill", "restart":
	default:
		return fmt.Errorf("unknown kind %s (use latency, down, pause, kill or restart)", f.Kind)
	}
	if needDuration && f.DurationMS == 0 {
		return fmt.Errorf("%s needs duration_ms > 0", f.Kind)
	}
	if f.AtMS > maxMS || f.DurationMS > maxMS {
		return fmt.Errorf("at_ms and duration_ms must be at most %d", maxMS)
	}
	return nil
}

// Executor applies faults to a running stack.
type Executor struct {
	Toxi    *Toxiproxy
	Docker  docker.Client
	Project string
	Targets map[string]Target
}

type revertFn func(ctx context.Context) error

// apply starts one fault. The returned revert is nil when nothing is to be undone at the end of the fault.
func (x *Executor) apply(ctx context.Context, f Fault) (revert revertFn, revertKind string, err error) {
	t := x.Targets[f.Role]
	switch f.Kind {
	case "latency":
		made := map[string]string{} // proxy → toxic
		undo := func(ctx context.Context) error {
			var errs []error
			for _, p := range t.Proxies {
				if name, ok := made[p]; ok {
					errs = append(errs, x.Toxi.RemoveToxic(ctx, p, name))
				}
			}
			return errors.Join(errs...)
		}
		for _, p := range t.Proxies {
			name, err := x.Toxi.AddLatency(ctx, p, f.LatencyMS, f.JitterMS)
			if err != nil {
				_ = undo(context.WithoutCancel(ctx))
				return nil, "", err
			}
			made[p] = name
		}
		return undo, "latency_end", nil
	case "down":
		set := func(ctx context.Context, enabled bool) error {
			var errs []error
			for _, p := range t.Proxies {
				errs = append(errs, x.Toxi.SetEnabled(ctx, p, enabled))
			}
			return errors.Join(errs...)
		}
		if err := set(ctx, false); err != nil {
			_ = set(context.WithoutCancel(ctx), true)
			return nil, "", err
		}
		return func(ctx context.Context) error { return set(ctx, true) }, "up", nil
	case "pause":
		if err := x.Docker.ComposePause(ctx, x.Project, t.Services...); err != nil {
			return nil, "", err
		}
		return func(ctx context.Context) error { return x.Docker.ComposeUnpause(ctx, x.Project, t.Services...) }, "unpause", nil
	case "kill":
		if err := x.Docker.ComposeKill(ctx, x.Project, t.Services...); err != nil {
			return nil, "", err
		}
		if f.DurationMS == 0 {
			return nil, "", nil
		}
		return func(ctx context.Context) error { return x.Docker.ComposeStart(ctx, x.Project, t.Services...) }, "start", nil
	case "restart":
		if err := x.Docker.ComposeKill(ctx, x.Project, t.Services...); err != nil {
			return nil, "", err
		}
		return nil, "", x.Docker.ComposeStart(ctx, x.Project, t.Services...)
	}
	return nil, "", fmt.Errorf("unknown kind %s", f.Kind)
}

// Run applies each fault at t0+at_ms and reverts it duration_ms later, and returns one entry per action
// (apply and revert) ordered by time. When ctx ends, faults not yet started are dropped and the ones in
// effect are reverted before Run returns.
func (x *Executor) Run(ctx context.Context, t0 time.Time, fs []Fault) []engine.AppliedFault {
	var mu sync.Mutex
	out := []engine.AppliedFault{}
	elapsed := func() uint64 { return uint64(max(time.Since(t0), 0)) } //nolint:gosec // clamped at 0
	note := func(at uint64, kind, role string, err error) {            // at: when the action began, before Docker or Toxiproxy answered
		a := engine.AppliedFault{AtNs: at, Role: role, Kind: kind}
		if err != nil {
			a.Error = err.Error()
		}
		mu.Lock()
		out = append(out, a)
		mu.Unlock()
	}
	var wg sync.WaitGroup
	for _, f := range fs {
		wg.Go(func() {
			if sleepUntil(ctx, t0.Add(ms(f.AtMS))) != nil {
				return
			}
			at := elapsed()
			revert, revertKind, err := x.apply(ctx, f)
			note(at, f.Kind, f.Role, err)
			if err != nil || revert == nil {
				return
			}
			_ = sleepUntil(ctx, t0.Add(ms(f.AtMS+f.DurationMS))) // ctx done: revert at once
			rctx, cancel := context.WithTimeout(context.WithoutCancel(ctx), revertTimeout)
			defer cancel()
			at = elapsed()
			note(at, revertKind, f.Role, revert(rctx))
		})
	}
	wg.Wait()
	sort.SliceStable(out, func(i, j int) bool { return out[i].AtNs < out[j].AtNs })
	return out
}

// Cleanup puts the stack back: every proxy enabled and clean, every target service unpaused and running.
func (x *Executor) Cleanup(ctx context.Context) error {
	var svcs []string
	for _, t := range x.Targets {
		for _, s := range t.Services {
			if !slices.Contains(svcs, s) {
				svcs = append(svcs, s)
			}
		}
	}
	slices.Sort(svcs)
	errs := []error{x.Toxi.Reset(ctx)}
	for _, s := range svcs { // one by one: Compose fails on a container that is not paused, and stops there
		if err := x.Docker.ComposeUnpause(ctx, x.Project, s); err != nil && !strings.Contains(err.Error(), "is not paused") {
			errs = append(errs, err)
		}
	}
	if len(svcs) > 0 {
		errs = append(errs, x.Docker.ComposeStart(ctx, x.Project, svcs...))
	}
	return errors.Join(errs...)
}

func ms(v uint64) time.Duration { return time.Duration(v) * time.Millisecond } //nolint:gosec // validated ≤ maxMS

func sleepUntil(ctx context.Context, t time.Time) error {
	tm := time.NewTimer(time.Until(t))
	defer tm.Stop()
	select {
	case <-ctx.Done():
		return ctx.Err()
	case <-tm.C:
		return nil
	}
}
