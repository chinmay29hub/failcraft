package faults

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"strconv"
	"strings"
	"time"

	"github.com/chinmay29hub/failcraft/cli/internal/docker"
	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
)

// patroniPromoteTimeout bounds the wait for a promoted primary after the kill.
var patroniPromoteTimeout = 60 * time.Second

// KillPatroniLeader asks a Patroni node's GET /cluster who leads, kills that node's container and returns its
// name. The nodes are the services <box>-0, <box>-1, ... with REST port 8008 published on the loopback.
func KillPatroniLeader(ctx context.Context, d docker.Client, project, box string) (string, error) {
	leader, err := FindPatroniLeader(ctx, d, project, box)
	if err != nil {
		return "", err
	}
	if err := d.ComposeKill(ctx, project, leader); err != nil {
		return "", err
	}
	return leader, nil
}

// FindPatroniLeader names the node that leads the box's cluster.
func FindPatroniLeader(ctx context.Context, d docker.Client, project, box string) (string, error) {
	cs, err := d.ComposePs(ctx, project)
	if err != nil {
		return "", err
	}
	var errs []error
	for _, c := range cs {
		if !strings.HasPrefix(c.Service, box+"-") || strings.Contains(c.Service, "-etcd-") || c.State != "running" {
			continue
		}
		for _, p := range c.Publishers {
			if p.TargetPort != 8008 || p.PublishedPort == 0 {
				continue
			}
			leader, err := patroniLeader(ctx, "http://127.0.0.1:"+strconv.Itoa(p.PublishedPort))
			if err != nil {
				errs = append(errs, err)
				continue
			}
			return leader, nil
		}
	}
	return "", errors.Join(append([]error{fmt.Errorf("no Patroni leader found for %s", box)}, errs...)...)
}

func patroniLeader(ctx context.Context, base string) (string, error) {
	ctx, cancel := context.WithTimeout(ctx, 3*time.Second)
	defer cancel()
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, base+"/cluster", nil)
	if err != nil {
		return "", err
	}
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		return "", err
	}
	defer func() { _ = resp.Body.Close() }()
	var body struct {
		Members []struct{ Name, Role string } `json:"members"`
	}
	if err := json.NewDecoder(resp.Body).Decode(&body); err != nil {
		return "", err
	}
	for _, m := range body.Members {
		if m.Role == "leader" || m.Role == "primary" {
			return m.Name, nil
		}
	}
	return "", errors.New("the cluster has no leader")
}

// failoverPatroni kills the leader. The node is started again at the end of the fault and rejoins as a replica.
// With PGOrders set it also counts the commits the failover lost: it stops the clients, cuts the leader's WAL
// stream (what the replication lag still holds is dropped, as when a primary dies), counts the orders on the leader,
// kills it, waits for the promoted node and counts again. The difference is the acknowledged commits that vanished.
func (x *Executor) failoverPatroni(ctx context.Context, t Target) (revertFn, string, error) {
	if err := ctx.Err(); err != nil {
		return nil, "", err
	}
	ctx, cancel := context.WithTimeout(context.WithoutCancel(ctx), revertTimeout+patroniPromoteTimeout)
	defer cancel()
	if x.PGOrders == nil || x.Toxi == nil {
		leader, err := KillPatroniLeader(ctx, x.Docker, x.Project, t.CNPG)
		if err != nil {
			return nil, "", err
		}
		return func(ctx context.Context) error { return x.Docker.ComposeStart(ctx, x.Project, leader) }, "start", nil
	}
	leader, err := FindPatroniLeader(ctx, x.Docker, x.Project, t.CNPG)
	if err != nil {
		return nil, "", err
	}
	stock := x.Targets["stock_store"].Proxies
	setStock := func(ctx context.Context, on bool) error {
		var errs []error
		for _, p := range stock {
			errs = append(errs, x.Toxi.SetEnabled(ctx, p, on))
		}
		return errors.Join(errs...)
	}
	repl := flashsale.PatroniReplProxy(leader)
	reopen := func(ctx context.Context) error {
		return errors.Join(setStock(ctx, true), x.Toxi.SetEnabled(ctx, repl, true))
	}
	fail := func(err error) (revertFn, string, error) {
		return nil, "", errors.Join(err, reopen(context.WithoutCancel(ctx)), x.Docker.ComposeStart(context.WithoutCancel(ctx), x.Project, leader))
	}
	if err := setStock(ctx, false); err != nil {
		return fail(err)
	}
	if err := x.Toxi.SetEnabled(ctx, repl, false); err != nil {
		return fail(err)
	}
	before, err := x.PGOrders(ctx)
	if err != nil {
		return fail(fmt.Errorf("count orders before the failover: %w", err))
	}
	if err := x.Docker.ComposeKill(ctx, x.Project, leader); err != nil {
		return fail(err)
	}
	start := func(ctx context.Context) error {
		return errors.Join(x.Docker.ComposeStart(ctx, x.Project, leader), reopen(ctx))
	}
	var after int64
	for {
		if after, err = x.PGOrders(ctx); err == nil {
			break
		}
		select {
		case <-ctx.Done():
			return nil, "", errors.Join(fmt.Errorf("no promoted primary after the failover: %w", err), start(context.WithoutCancel(ctx)))
		case <-time.After(500 * time.Millisecond):
		}
	}
	if err := setStock(ctx, true); err != nil {
		return nil, "", errors.Join(err, start(context.WithoutCancel(ctx)))
	}
	if x.Counter != nil {
		x.Counter(flashsale.MetricID("failover_lost_writes_total", "box", t.CNPG), uint64(max(0, before-after))) //nolint:gosec // clamped at 0
	}
	return start, "start", nil
}
