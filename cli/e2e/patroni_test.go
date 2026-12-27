//go:build e2e

package e2e

import (
	"context"
	"encoding/json"
	"fmt"
	"net/http"
	"slices"
	"testing"
	"time"

	"github.com/jackc/pgx/v5"

	"github.com/chinmay29hub/failcraft/cli/internal/docker"
	"github.com/chinmay29hub/failcraft/cli/internal/faults"
	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

// patroniDesign is preset 4 with a 3-node Patroni cluster (1 primary, 2 replicas) behind the box "pg".
func patroniDesign(t *testing.T, replication string) []byte {
	return patch(t, preset(t, 4), map[string]any{
		"/boxes/3/replication": map[string]any{"kind": replication, "replicas": 2, "lag": map[string]any{"kind": "constant", "ns": 1_000_000}},
	})
}

type patroniStack struct {
	t       *testing.T
	dc      docker.Client
	state   stack.State
	haproxy string // the published :5000
	rest    map[string]string
	toxi    *faults.Toxiproxy
}

func openPatroni(t *testing.T) *patroniStack {
	t.Helper()
	h := home(t)
	state, err := stack.LoadState(h, flashsale.SimID)
	if err != nil {
		t.Fatal(err)
	}
	dc := (docker.Client{Exec: docker.SystemExec}).In(stack.Dir(h, flashsale.SimID))
	cs, err := dc.ComposePs(t.Context(), project)
	if err != nil {
		t.Fatal(err)
	}
	eps := stack.Endpoints(cs)
	p := &patroniStack{t: t, dc: dc, state: state, haproxy: eps["pg"][5000], rest: map[string]string{}}
	for _, n := range []string{"pg-0", "pg-1", "pg-2"} {
		p.rest[n] = eps[n][8008]
	}
	p.toxi = &faults.Toxiproxy{Base: "http://" + eps[flashsale.ToxiproxyService][flashsale.ToxiproxyAPIPort]}
	if p.haproxy == "" {
		t.Fatalf("HAProxy has no published :5000: %v", eps["pg"])
	}
	return p
}

// members asks every reachable node for GET /cluster and returns the leader and the replicas it reports.
func (p *patroniStack) members() (leader string, replicas []string) {
	for _, addr := range p.rest {
		resp, err := http.Get("http://" + addr + "/cluster") //nolint:noctx // short test probe
		if err != nil {
			continue
		}
		var body struct {
			Members []struct{ Name, Role, State string } `json:"members"`
		}
		err = json.NewDecoder(resp.Body).Decode(&body)
		_ = resp.Body.Close()
		if err != nil {
			continue
		}
		leader, replicas = "", nil
		for _, m := range body.Members {
			switch {
			case m.Role == "leader" && m.State == "running":
				leader = m.Name
			case m.Role == "replica" || m.Role == "sync_standby":
				if m.State == "streaming" {
					replicas = append(replicas, m.Name)
				}
			}
		}
		if leader != "" {
			return leader, replicas
		}
	}
	return "", nil
}

// leaderViaPatronictl asks a node other than skip, from inside its container: a container that was cut off the
// network and put back loses its published ports.
func (p *patroniStack) leaderViaPatronictl(skip string) string {
	for n := range p.rest {
		if n == skip {
			continue
		}
		out, err := docker.SystemExec(p.t.Context(), nil, "exec", p.container(n), "patronictl", "-c", "/etc/patroni.yml", "list", "-f", "json")
		if err != nil {
			continue
		}
		var members []struct{ Member, Role, State string }
		if json.Unmarshal(out, &members) != nil {
			continue
		}
		for _, m := range members {
			if m.Role == "Leader" && m.State == "running" {
				return m.Member
			}
		}
	}
	return ""
}

func (p *patroniStack) waitHealthy() (leader string, replicas []string) {
	p.t.Helper()
	deadline := time.Now().Add(120 * time.Second)
	for time.Now().Before(deadline) {
		if leader, replicas = p.members(); leader != "" && len(replicas) == 2 {
			return leader, replicas
		}
		time.Sleep(time.Second)
	}
	p.t.Fatalf("no healthy 3-node cluster: leader %q replicas %v", leader, replicas)
	return "", nil
}

// connect dials the primary through HAProxy.
func (p *patroniStack) connect(ctx context.Context) (*pgx.Conn, error) {
	return pgx.Connect(ctx, flashsale.SuperDSN(p.haproxy, p.state.Secrets.PGSuper))
}

// onPrimary runs f on a fresh HAProxy connection, retrying until the route reaches a primary.
func (p *patroniStack) onPrimary(f func(ctx context.Context, c *pgx.Conn) error) {
	p.t.Helper()
	var last error
	for deadline := time.Now().Add(120 * time.Second); time.Now().Before(deadline); time.Sleep(time.Second) {
		ctx, cancel := context.WithTimeout(p.t.Context(), 10*time.Second)
		c, err := p.connect(ctx)
		if err == nil {
			var inRecovery bool
			if err = c.QueryRow(ctx, "SELECT pg_is_in_recovery()").Scan(&inRecovery); err == nil && inRecovery {
				err = fmt.Errorf("HAProxy :5000 reached a replica")
			}
			if err == nil {
				err = f(ctx, c)
			}
			_ = c.Close(context.WithoutCancel(ctx))
		}
		cancel()
		if err == nil {
			return
		}
		last = err
	}
	p.t.Fatalf("no primary behind HAProxy: %v", last)
}

func (p *patroniStack) container(node string) string { return project + "-" + node + "-1" }

func (p *patroniStack) net(verb string, node string) {
	p.t.Helper()
	args := []string{"network", verb, project + "_default", p.container(node)}
	if verb == "connect" {
		args = []string{"network", "connect", "--alias", node, project + "_default", p.container(node)}
	}
	if _, err := docker.SystemExec(context.WithoutCancel(p.t.Context()), nil, args...); err != nil {
		p.t.Fatal(err)
	}
}

// partition cuts the nodes off the Compose network (the primary and HAProxy stay connected to each other) and
// returns the function that heals it.
func (p *patroniStack) partition(nodes []string) (heal func()) {
	for _, n := range nodes {
		p.net("disconnect", n)
	}
	healed := false
	heal = func() {
		if !healed {
			healed = true
			for _, n := range nodes {
				p.net("connect", n)
			}
		}
	}
	p.t.Cleanup(heal)
	return heal
}

func (p *patroniStack) waitCaughtUp() {
	p.t.Helper()
	p.onPrimary(func(ctx context.Context, c *pgx.Conn) error {
		for range 60 {
			var ok bool
			err := c.QueryRow(ctx, "SELECT count(*) = 2 AND bool_and(replay_lsn >= pg_current_wal_lsn()) FROM pg_stat_replication").Scan(&ok)
			if err == nil && ok {
				return nil
			}
			time.Sleep(500 * time.Millisecond)
		}
		return fmt.Errorf("replicas did not catch up")
	})
}

// patroniFailover writes 30 rows while the cluster is healthy (phase A), cuts both replicas off, tries 5 more
// writes (phase B) and counts how many commits the primary acknowledged, kills the primary, heals the network,
// waits for a new primary and reads which rows it has.
func patroniFailover(t *testing.T, replication string) (ackedB int, present map[int]bool, oldLeader, newLeader string) {
	up(t, patroniDesign(t, replication))
	p := openPatroni(t)
	oldLeader, replicas := p.waitHealthy()
	p.onPrimary(func(ctx context.Context, c *pgx.Conn) error {
		_, err := c.Exec(ctx, "CREATE TABLE IF NOT EXISTS probe (id int PRIMARY KEY)")
		return err
	})
	p.waitCaughtUp()
	p.onPrimary(func(ctx context.Context, c *pgx.Conn) error {
		for i := range 30 {
			if _, err := c.Exec(ctx, "INSERT INTO probe VALUES ($1)", i); err != nil {
				return err
			}
		}
		return nil
	})
	heal := p.partition(replicas)
	if replication == "async" { // a synchronous primary acknowledges nothing here, and its replicas need the stream to elect
		// Replication crosses the leader's Toxiproxy proxy, which keeps its own TCP leg to each replica: bytes it had
		// already buffered would be retransmitted when the network heals and reach the replicas before the promotion.
		// Disabling the proxy closes those legs, so phase B's commits stay unreplicated.
		proxy := flashsale.PatroniReplProxy(oldLeader)
		if err := p.toxi.SetEnabled(t.Context(), proxy, false); err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { _ = p.toxi.SetEnabled(context.WithoutCancel(t.Context()), proxy, true) })
	}
	p.onPrimary(func(ctx context.Context, c *pgx.Conn) error {
		for i := 100; i < 105; i++ {
			start := time.Now()
			wctx, cancel := context.WithTimeout(ctx, 1500*time.Millisecond)
			_, err := c.Exec(wctx, "INSERT INTO probe VALUES ($1)", i)
			cancel()
			if err == nil && time.Since(start) < time.Second {
				ackedB++
			} else if err != nil {
				return nil // a blocked or broken connection ends phase B
			}
		}
		return nil
	})
	killed, err := faults.KillPatroniLeader(t.Context(), p.dc, project, "pg")
	if err != nil {
		t.Fatal(err)
	}
	if killed != oldLeader {
		t.Fatalf("killed %s, but the leader was %s", killed, oldLeader)
	}
	heal()
	present = map[int]bool{}
	p.onPrimary(func(ctx context.Context, c *pgx.Conn) error {
		rows, err := c.Query(ctx, "SELECT id FROM probe")
		if err != nil {
			return err
		}
		clear(present)
		for rows.Next() {
			var id int
			if err := rows.Scan(&id); err != nil {
				return err
			}
			present[id] = true
		}
		return rows.Err()
	})
	for deadline := time.Now().Add(60 * time.Second); time.Now().Before(deadline) && (newLeader == "" || newLeader == oldLeader); time.Sleep(time.Second) {
		newLeader = p.leaderViaPatronictl(oldLeader)
	}
	return ackedB, present, oldLeader, newLeader
}

func lostIDs(present map[int]bool, from, to int) (lost int) {
	for i := from; i < to; i++ {
		if !present[i] {
			lost++
		}
	}
	return lost
}

// TestPatroniTopologyRoutesToPrimary boots the 3 etcd + 3 Patroni + HAProxy topology through `failcraft up`, checks
// that :5000 reaches the primary and that a real run works through it.
func TestPatroniTopologyRoutesToPrimary(t *testing.T) {
	up(t, patroniDesign(t, "async"))
	p := openPatroni(t)
	leader, replicas := p.waitHealthy()
	if len(replicas) != 2 || slices.Contains(replicas, leader) {
		t.Fatalf("leader %s, replicas %v", leader, replicas)
	}
	p.onPrimary(func(ctx context.Context, c *pgx.Conn) error { // onPrimary fails when :5000 reaches a replica
		var inRecovery bool
		return c.QueryRow(ctx, "SELECT pg_is_in_recovery()").Scan(&inRecovery)
	})
	scenario := patch(t, defaultScenario(t), map[string]any{"/buyers/count": 200, "/skus/0/stock": 200})
	rf, ledger := runReal(t, scenario, seed2a)
	if goodput(ledger) == 0 {
		t.Error("no order confirmed through HAProxy and Patroni")
	}
	assertCheckStatus(t, rf, "oversold", "pass")
}

// TestPatroniAsyncLosesUnreplicatedWrites: an asynchronous primary acknowledges commits its replicas never saw, and
// the new primary after a failover lacks them. Rows written while the cluster was healthy survive.
func TestPatroniAsyncLosesUnreplicatedWrites(t *testing.T) {
	acked, present, oldLeader, newLeader := patroniFailover(t, "async")
	t.Logf("async: killed %s, new primary %s, %d phase-B commits acknowledged, %d of them lost", oldLeader, newLeader, acked, lostIDs(present, 100, 100+acked))
	if newLeader == "" || newLeader == oldLeader {
		t.Errorf("new primary %q after the failover of %q", newLeader, oldLeader)
	}
	if n := lostIDs(present, 0, 30); n != 0 {
		t.Errorf("%d replicated rows were lost", n)
	}
	if acked == 0 || lostIDs(present, 100, 100+acked) == 0 {
		t.Errorf("acknowledged %d unreplicated commits and lost %d, want loss", acked, lostIDs(present, 100, 100+acked))
	}
}

// TestPatroniSyncModeKeepsAckedWrites: with synchronous_mode the primary does not acknowledge a commit its sync
// standby has not got, so no acknowledged write is lost.
func TestPatroniSyncModeKeepsAckedWrites(t *testing.T) {
	acked, present, oldLeader, newLeader := patroniFailover(t, "sync")
	t.Logf("sync: killed %s, new primary %s, %d phase-B commits acknowledged", oldLeader, newLeader, acked)
	if newLeader == "" || newLeader == oldLeader {
		t.Errorf("new primary %q after the failover of %q", newLeader, oldLeader)
	}
	if n := lostIDs(present, 0, 30); n != 0 {
		t.Errorf("%d acknowledged rows were lost", n)
	}
	if n := lostIDs(present, 100, 100+acked); n != 0 {
		t.Errorf("%d of %d acknowledged commits were lost", n, acked)
	}
	if acked != 0 {
		t.Errorf("%d commits were acknowledged while both replicas were unreachable", acked)
	}
}
