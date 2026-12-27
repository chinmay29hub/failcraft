// Package faults injects the faults of a real run: network faults through Toxiproxy (latency, down) and
// container faults through Docker Compose (pause, kill, restart).
package faults

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"slices"
	"sort"
	"strings"
	"sync"
	"time"

	"github.com/chinmay29hub/failcraft/cli/internal/docker"
	"github.com/chinmay29hub/failcraft/cli/internal/engine"
	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
	"github.com/chinmay29hub/failcraft/cli/internal/kube"
	"github.com/chinmay29hub/failcraft/cli/internal/kube/render"
)

const (
	maxFaults     = 100
	maxMS         = 24 * 60 * 60 * 1000 // a day; keeps at_ms and duration_ms far from overflowing time.Duration
	revertTimeout = 30 * time.Second
	resetRetry    = 2 * time.Second
)

// Fault is one thing to break during a run (A11). Role names a link role of the design.
type Fault struct {
	AtMS       uint64  `json:"at_ms"`
	Role       string  `json:"role"`                  // stock_store | payment_provider (P6a)
	Kind       string  `json:"kind"`                  // latency | down | pause | kill | restart | failover
	DurationMS uint64  `json:"duration_ms,omitempty"` // required > 0 for latency/down/pause; kill: 0 → start again at Cleanup
	LatencyMS  uint32  `json:"latency_ms,omitempty"`  // required > 0 for latency
	JitterMS   uint32  `json:"jitter_ms,omitempty"`
	Replicas   *uint32 `json:"replicas,omitempty"` // scale: the count to set
	LossPct    uint32  `json:"loss_pct,omitempty"` // loss: 1..100

	chaos *flashsale.ChaosSpec // kind "chaos": a chaos box of the design
	// kind "rollout": a deployment's Argo rollout. It starts a new build whose pods fail badRate of their requests,
	// on this Rollout; duration_ms (when set) is how long until the abort rolls it back.
	rolloutWorkload string
	badRate         string
}

// Target is what a role's faults act on: the Toxiproxy proxies and the Compose services behind it.
type Target struct {
	Proxies, Services []string
	Workloads         []string // Kubernetes workload names; the pods carry app.kubernetes.io/name=<workload>
	ReplicatedValkey  string
	PatroniNodes      []string // the nodes of the Patroni cluster behind CNPG; each has a replication proxy
	ReplLagMS         uint32   // the design's replication lag, applied to the replication proxies for the run
	ReplJitterMS      uint32
	CNPG              string // a postgres box with replicas: a CloudNativePG Cluster of this name on Kubernetes, a Patroni cluster on Docker
}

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
		if len(t.Services) == 1 && r == "stock_store" {
			for _, box := range d.Boxes {
				if box.ID == t.Services[0] && box.Kind == "cache_kv" && flashsale.ValkeyReplicas(box) > 0 {
					t.ReplicatedValkey = box.ID
				}
				if box.ID == t.Services[0] && flashsale.PostgresReplicas(box) > 0 {
					t.CNPG = box.ID
					t.PatroniNodes = flashsale.PatroniNodes(box)
					t.ReplLagMS, t.ReplJitterMS, _ = flashsale.ReplicationDelay(box)
				}
			}
		}
		out[r] = t
	}
	return out
}

// FromScenario reads the scenario's fault timeline without interpreting its other settings.
func FromScenario(scenario json.RawMessage) ([]Fault, error) {
	var source struct {
		Faults json.RawMessage `json:"faults"`
	}
	if err := json.Unmarshal(scenario, &source); err != nil {
		return nil, fmt.Errorf("scenario: %w", err)
	}
	if source.Faults == nil {
		return nil, nil
	}
	var entries []json.RawMessage
	if err := json.Unmarshal(source.Faults, &entries); err != nil {
		return nil, fmt.Errorf("scenario.faults: %w", err)
	}
	if entries == nil {
		return nil, errors.New("scenario.faults: expected an array")
	}
	if len(entries) > maxFaults {
		return nil, fmt.Errorf("at most %d faults, got %d", maxFaults, len(entries))
	}
	fs := make([]Fault, 0, len(entries))
	for i, entry := range entries {
		f, err := scenarioFault(entry)
		if err != nil {
			return nil, fmt.Errorf("fault %d: %w", i, err)
		}
		fs = append(fs, f)
	}
	return fs, nil
}

func decodeStrict(data json.RawMessage, dst any) error {
	dec := json.NewDecoder(bytes.NewReader(data))
	dec.DisallowUnknownFields()
	return dec.Decode(dst)
}

func scenarioFault(entry json.RawMessage) (Fault, error) {
	var raw struct {
		AtMS   *uint32         `json:"at_ms"`
		Target string          `json:"target"`
		Kind   json.RawMessage `json:"kind"`
	}
	if err := decodeStrict(entry, &raw); err != nil {
		return Fault{}, err
	}
	if raw.AtMS == nil || raw.Target == "" || raw.Kind == nil {
		return Fault{}, errors.New("expected at_ms, target and kind")
	}
	var tag struct {
		Kind string `json:"kind"`
	}
	if err := json.Unmarshal(raw.Kind, &tag); err != nil {
		return Fault{}, err
	}
	if tag.Kind == "" {
		return Fault{}, errors.New("kind.kind is required")
	}
	f := Fault{AtMS: uint64(*raw.AtMS), Role: raw.Target, Kind: tag.Kind}
	switch tag.Kind {
	case "latency":
		var p struct {
			Kind       string `json:"kind"`
			DurationMS uint32 `json:"duration_ms"`
			LatencyMS  uint32 `json:"latency_ms"`
			JitterMS   uint32 `json:"jitter_ms"`
		}
		if err := decodeStrict(raw.Kind, &p); err != nil {
			return Fault{}, err
		}
		f.DurationMS, f.LatencyMS, f.JitterMS = uint64(p.DurationMS), p.LatencyMS, p.JitterMS
	case "down", "pause", "kill", "restart", "partition":
		var p struct {
			Kind       string `json:"kind"`
			DurationMS uint32 `json:"duration_ms"`
		}
		if err := decodeStrict(raw.Kind, &p); err != nil {
			return Fault{}, err
		}
		f.DurationMS = uint64(p.DurationMS)
	case "failover", "deploy":
		var p struct {
			Kind string `json:"kind"`
		}
		if err := decodeStrict(raw.Kind, &p); err != nil {
			return Fault{}, err
		}
	case "loss", "scale", "cordon": // Kubernetes only; Validate refuses them elsewhere
		var p struct {
			Kind       string  `json:"kind"`
			DurationMS uint32  `json:"duration_ms"`
			LossPct    uint32  `json:"loss_pct"`
			Replicas   *uint32 `json:"replicas"`
		}
		if err := decodeStrict(raw.Kind, &p); err != nil {
			return Fault{}, err
		}
		f.DurationMS, f.LossPct, f.Replicas = uint64(p.DurationMS), p.LossPct, p.Replicas
	default:
		return Fault{}, fmt.Errorf("kind %s is simulation only (real mode runs latency, down, pause, kill, restart, failover, loss, scale, cordon, deploy)", tag.Kind)
	}
	return f, nil
}

// Validate checks every fault against the role targets of the design. Errors read "fault <i>: <reason>".
func Validate(fs []Fault, targets map[string]Target, caps Capabilities) error {
	if len(fs) > maxFaults {
		return fmt.Errorf("at most %d faults, got %d", maxFaults, len(fs))
	}
	for i, f := range fs {
		if err := validate(f, targets, caps); err != nil {
			return fmt.Errorf("fault %d: %w", i, err)
		}
	}
	return nil
}

func validate(f Fault, targets map[string]Target, caps Capabilities) error {
	t := targets[f.Role]
	if len(t.Proxies) == 0 && len(t.Services) == 0 && len(t.Workloads) == 0 {
		return fmt.Errorf("role %s has no real-mode target", f.Role)
	}
	switch f.Kind {
	case "scale", "cordon", "deploy", "loss", "partition", "chaos", "rollout":
		if !caps.Kube {
			return fmt.Errorf("kind %s needs --target k8s", f.Kind)
		}
	}
	switch f.Kind {
	case "pause", "loss", "partition", "chaos":
		if caps.Kube && !caps.ChaosMesh {
			return fmt.Errorf("kind %s on Kubernetes needs the chaos box with engine chaos_mesh", f.Kind)
		}
	}
	switch f.Kind {
	case "pause", "kill", "restart":
		if len(t.Services) == 0 && len(t.Workloads) == 0 {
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
	case "loss":
		if f.LossPct < 1 || f.LossPct > 100 {
			return errors.New("loss needs loss_pct in 1..100")
		}
		needDuration = true
	case "partition":
		if len(targets["checkout"].Workloads) == 0 || f.Role == "checkout" {
			return errors.New("partition needs a non-checkout role and a checkout workload")
		}
		needDuration = true
	case "scale":
		if f.Replicas == nil || *f.Replicas > 100 {
			return errors.New("scale needs replicas in 0..100")
		}
		needDuration = true
	case "cordon":
		needDuration = true
	case "deploy":
		if f.Role != "checkout" {
			return errors.New("deploy targets the role checkout only")
		}
	case "rollout":
		if f.Role != "checkout" || f.rolloutWorkload == "" {
			return errors.New("rollout targets the role checkout only")
		}
	case "chaos":
		if _, err := render.Chaos("x", "x", "x", "x", "x", *f.chaos); err != nil {
			return err
		}
	case "kill", "restart":
	case "failover":
		if targets[f.Role].CNPG == "" && targets[f.Role].ReplicatedValkey == "" { // CNPG: CloudNativePG or Patroni
			return fmt.Errorf("failover needs a replicated cache_kv or postgres on role %s", f.Role)
		}
		if f.DurationMS != 0 {
			return errors.New("failover does not take a duration")
		}
	default:
		return fmt.Errorf("unknown kind %s (use latency, down, pause, kill, restart, failover, loss, partition, scale, cordon or deploy)", f.Kind)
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
	Valkey  ValkeyFailover
	SKUs    []string
	Counter func(id string, n uint64)
	// PGOrders counts the orders on the Patroni primary behind the store, reached through its HAProxy. It lets a
	// failover count the commits it lost; nil: the failover only kills the leader.
	PGOrders func(ctx context.Context) (int64, error)

	Kube      *kube.Cluster // non-nil: faults act on Kubernetes pods, nodes and Chaos Mesh objects, not Docker
	ChaosMesh bool
	Sim       string // labels the Chaos Mesh objects
}

type ValkeyFailover interface {
	Values(ctx context.Context, skus []string) (map[string]int64, error)
	Fence(ctx context.Context) error
	PromoteFirst(ctx context.Context, skus []string) (map[string]int64, error)
}

type revertFn func(ctx context.Context) error

// apply starts one fault. The returned revert is nil when nothing is to be undone at the end of the fault.
func (x *Executor) apply(ctx context.Context, f Fault) (revert revertFn, revertKind string, err error) {
	t := x.Targets[f.Role]
	if x.Kube != nil {
		switch f.Kind {
		case "kill", "restart", "scale", "cordon", "deploy", "pause", "loss", "partition", "chaos", "rollout":
			return x.applyKube(ctx, f)
		case "failover":
			if t.CNPG != "" {
				return x.failoverCNPG(ctx, t.CNPG)
			}
		}
	}
	if f.Kind == "failover" && t.CNPG != "" { // Docker: a replicated Postgres is a Patroni cluster
		return x.failoverPatroni(ctx, t)
	}
	if (f.Kind == "latency" || f.Kind == "down") && x.Toxi == nil {
		return nil, "", errors.New("this stack has no fault proxy to inject through")
	}
	switch f.Kind {
	case "failover":
		return x.failover(ctx, t)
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
	case "kill", "restart":
		if err := x.Docker.ComposeKill(ctx, x.Project, t.Services...); err != nil {
			return nil, "", err
		}
		start := func(ctx context.Context) error { return x.Docker.ComposeStart(ctx, x.Project, t.Services...) }
		if f.DurationMS > 0 {
			return start, "start", nil
		}
		if f.Kind == "restart" {
			return nil, "", start(ctx)
		}
		return nil, "", nil
	}
	return nil, "", fmt.Errorf("unknown kind %s", f.Kind)
}

func (x *Executor) failover(ctx context.Context, target Target) (revertFn, string, error) {
	if x.Valkey == nil || target.ReplicatedValkey == "" {
		return nil, "", errors.New("managed Valkey failover is unavailable")
	}
	if err := ctx.Err(); err != nil {
		return nil, "", err
	}
	// A scheduled failover may overlap the final request. Finish the cutover once it has started.
	ctx, cancel := context.WithTimeout(context.WithoutCancel(ctx), revertTimeout)
	defer cancel()
	if err := x.Valkey.Fence(ctx); err != nil {
		return nil, "", err
	}
	before, err := x.Valkey.Values(ctx, x.SKUs)
	if err != nil {
		return nil, "", err
	}
	start := func(ctx context.Context) error {
		return x.Docker.ComposeStart(ctx, x.Project, target.ReplicatedValkey)
	}
	if err := x.Docker.ComposeKill(ctx, x.Project, target.ReplicatedValkey); err != nil {
		return start, "start", err
	}
	after, err := x.Valkey.PromoteFirst(ctx, x.SKUs)
	if err != nil {
		rctx, cancel := context.WithTimeout(context.WithoutCancel(ctx), revertTimeout)
		defer cancel()
		return nil, "", errors.Join(err, start(rctx))
	}
	if x.Counter != nil {
		var lost uint64
		for id, value := range after {
			lost += uint64(max(0, value-before[id])) //nolint:gosec // stock loss cannot be negative
		}
		x.Counter(flashsale.MetricID("failover_lost_writes_total", "box", target.ReplicatedValkey), lost)
	}
	return start, "start", nil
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
	if err := x.applyReplicationLag(ctx); err != nil {
		note(elapsed(), "replication_lag", "stock_store", err)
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
			if revert == nil {
				return
			}
			if f.Kind == "failover" {
				<-ctx.Done()
			} else if err == nil {
				_ = sleepUntil(ctx, t0.Add(ms(f.AtMS+f.DurationMS))) // ctx done: revert at once
			}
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

// applyReplicationLag delays each Patroni node's WAL stream by the design's replication lag, for the run (Cleanup's
// Toxiproxy reset removes it). Without it the replicas are never behind and a failover loses nothing.
func (x *Executor) applyReplicationLag(ctx context.Context) error {
	if x.Toxi == nil || x.Kube != nil {
		return nil
	}
	var errs []error
	for _, t := range x.Targets {
		if t.ReplLagMS == 0 {
			continue
		}
		for _, n := range t.PatroniNodes {
			_, err := x.Toxi.AddLatency(ctx, flashsale.PatroniReplProxy(n), t.ReplLagMS, t.ReplJitterMS)
			errs = append(errs, err)
		}
	}
	return errors.Join(errs...)
}

// Cleanup puts the stack back: every proxy enabled and clean, every target service unpaused and running.
func (x *Executor) Cleanup(ctx context.Context) error {
	var errs []error
	if x.Kube != nil {
		errs = append(errs, x.cleanupKube(ctx))
	}
	if x.Toxi != nil {
		errs = append(errs, x.resetToxi(ctx))
	}
	var svcs []string
	for _, t := range x.Targets {
		for _, s := range t.Services {
			if !slices.Contains(svcs, s) {
				svcs = append(svcs, s)
			}
		}
	}
	slices.Sort(svcs)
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

// resetToxi resets the proxies. On Kubernetes a killed store pod can keep Toxiproxy from answering for about two
// minutes (its accept loop waits in a dial to the dead pod), so the reset is retried until ctx ends.
func (x *Executor) resetToxi(ctx context.Context) error {
	for {
		err := x.Toxi.Reset(ctx)
		if err == nil || x.Kube == nil {
			return err
		}
		select {
		case <-ctx.Done():
			return err
		case <-time.After(resetRetry):
		}
	}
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
