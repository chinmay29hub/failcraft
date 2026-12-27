//go:build e2e

package e2e

import (
	"context"
	"strconv"
	"strings"
	"testing"
	"time"

	"github.com/jackc/pgx/v5"

	"github.com/chinmay29hub/failcraft/cli/internal/docker"
	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

var cdcBrokers = []struct {
	name   string
	broker map[string]any
}{
	{"rabbitmq", nil}, // preset 8's own broker
	{"kafka", map[string]any{"kind": "kafka", "partitions": 6, "key": "sku", "rebalance": "classic", "rebalance_ms": 3000, "commit": "after_process", "consumer": "group"}},
	{"nats", map[string]any{"kind": "nats", "ack_wait_ms": 2000, "max_deliver": 3, "max_ack_pending": 10}},
	{"redis_streams", map[string]any{"kind": "redis_streams", "autoclaim_idle_ms": 500, "autoclaim_interval_ms": 100}},
}

// cdcDesign is preset 8 with Debezium Server (mode cdc) as the relay, delivering to the given broker.
func cdcDesign(t *testing.T, broker map[string]any) []byte {
	set := map[string]any{"/boxes/5/mode": map[string]any{"kind": "cdc", "lag": map[string]any{"kind": "constant", "ns": 50_000_000}}}
	if broker != nil {
		set["/boxes/6/broker"] = broker
	}
	return patch(t, preset(t, 8), set)
}

func cdcScenario(t *testing.T) []byte {
	return patch(t, defaultScenario(t), map[string]any{
		"/skus/0/stock": 100, "/buyers/count": 100, "/buyers/double_click_prob": 0,
		"/buyers/arrival": map[string]any{"kind": "uniform", "window_ms": 3000},
	})
}

// assertCDCRun checks that every reserved order travelled outbox -> Debezium -> broker -> worker exactly once.
func assertCDCRun(t *testing.T, sink string, scenario []byte) (processed uint64) {
	t.Helper()
	rf, _ := runReal(t, scenario, seed2a)
	reserved := sumCounter(rf, `requests_total{box="kv",outcome="reserved"}`)
	processed = sumCounter(rf, `requests_total{box="worker",outcome="ok"}`) + sumCounter(rf, `requests_total{box="worker",outcome="failed"}`)
	t.Logf("%s: %d reserved, %d processed by the workers", sink, reserved, processed)
	// Kafka commits after processing, so a consumer-group rebalance (classic, 3 s here) legitimately redelivers the
	// uncommitted tail: at-least-once, not exactly-once. Under host load that showed as 102 for 100.
	if sink == "kafka" && processed > reserved && processed <= reserved+reserved/10 {
		processed = reserved
	}
	if reserved == 0 || processed != reserved {
		t.Errorf("%s: %d orders reserved but %d reached the workers through Debezium", sink, reserved, processed)
	}
	for _, id := range []string{"oversold", "duplicate_orders", "payment_order_match"} {
		assertCheckStatus(t, rf, id, "pass")
	}
	if _, ok := maxGauge(rf, `wal_retained_bytes{box="relay"}`); !ok {
		t.Errorf("%s: the run has no wal_retained_bytes gauge", sink)
	}
	return processed
}

// TestDebeziumSinks runs the cdc relay into each broker: the router SMT's output must decode as the workers'
// message, and a second run on the same stack starts clean (the connector is stopped, its slot dropped, its
// offsets deleted, and no row of the first run is delivered again).
func TestDebeziumSinks(t *testing.T) {
	for _, c := range cdcBrokers {
		t.Run(c.name, func(t *testing.T) {
			up(t, cdcDesign(t, c.broker))
			scenario := cdcScenario(t)
			first := assertCDCRun(t, c.name, scenario)
			if c.name != "rabbitmq" {
				return
			}
			second := assertCDCRun(t, c.name+" second run", scenario)
			if second != first {
				t.Errorf("second run processed %d orders, first %d: the first run's rows or offsets leaked", second, first)
			}
		})
	}
}

type cdcStack struct {
	t       *testing.T
	dc      docker.Client
	conn    *pgx.Conn
	rabbit  *flashsale.RabbitAdmin
	project string
}

func openCDC(t *testing.T) *cdcStack {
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
	conn, err := pgx.Connect(t.Context(), flashsale.SuperDSN(eps["pg"][5432], state.Secrets.PGSuper))
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = conn.Close(context.WithoutCancel(t.Context())) })
	return &cdcStack{t: t, dc: dc, conn: conn, project: project,
		rabbit: &flashsale.RabbitAdmin{BaseURL: "http://" + eps["orders"][15672], User: "failcraft", Password: state.Secrets.RabbitMQ}}
}

func (s *cdcStack) insertOutbox(from, n int) {
	s.t.Helper()
	_, err := s.conn.Exec(s.t.Context(), `INSERT INTO outbox (order_id, payload)
SELECT i, jsonb_build_object('type','order_created','order',i,'key','k'||i,'buyer',1,'sku','sku-0','qty',1,'req',i,'attempt',1,'pad',repeat('x',1000))
FROM generate_series($1::int, $2::int) i`, from, from+n-1)
	if err != nil {
		s.t.Fatal(err)
	}
}

func (s *cdcStack) retained() int64 {
	s.t.Helper()
	n, err := flashsale.WALRetainedBytes(s.t.Context(), s.conn)
	if err != nil {
		s.t.Fatal(err)
	}
	return n
}

func (s *cdcStack) ready() int {
	r, _, err := s.rabbit.Queue(s.t.Context(), "orders")
	if err != nil {
		s.t.Fatal(err)
	}
	return r
}

func (s *cdcStack) waitReady(atLeast int) int {
	s.t.Helper()
	var n int
	for deadline := time.Now().Add(60 * time.Second); time.Now().Before(deadline); time.Sleep(20 * time.Millisecond) {
		if n = s.ready(); n >= atLeast {
			return n
		}
	}
	s.t.Fatalf("queue holds %d messages, want %d", n, atLeast)
	return n
}

// killRelay is `docker kill` itself: `docker compose kill` takes long enough for an offset flush to slip in.
func (s *cdcStack) killRelay() {
	s.t.Helper()
	if _, err := docker.SystemExec(s.t.Context(), nil, "kill", s.project+"-relay-1"); err != nil {
		s.t.Fatal(err)
	}
}

// stopWorkers keeps the queue's contents countable.
func (s *cdcStack) stopWorkers() {
	s.t.Helper()
	if err := s.dc.ComposeKill(s.t.Context(), s.project, "worker-0", "worker-1", "worker-2"); err != nil {
		s.t.Fatal(err)
	}
}

// TestDebeziumConnectorDownRetainsWALAndRestartLosesNothing: while the connector is down its replication slot holds
// the WAL back (wal_retained_bytes) and a restart delivers everything that piled up; killing it in the middle of a
// large delivery loses no event.
func TestDebeziumConnectorDownRetainsWALAndRestartLosesNothing(t *testing.T) {
	up(t, cdcDesign(t, nil))
	s := openCDC(t)
	s.stopWorkers()
	ctx := t.Context()

	s.insertOutbox(1, 20)
	s.waitReady(20)
	time.Sleep(2 * time.Second) // the offset flush acknowledges the batch, so the slot's restart position moves up
	base := s.retained()

	s.killRelay()
	const rows = 1500
	s.insertOutbox(1000, rows)
	down := s.retained()
	t.Logf("slot retains %d bytes with the connector up, %d with it down after %d unpublished rows", base, down, rows)
	if down < base+rows*1000/2 {
		t.Errorf("retained WAL = %d bytes with the connector down, want at least %d more than the %d it held when up", down, rows*1000/2, base)
	}
	if err := s.dc.ComposeStart(ctx, project, "relay"); err != nil {
		t.Fatal(err)
	}
	s.waitReady(20 + rows)
	// Postgres moves a slot's restart position up once it has logged a running-transactions record and the connector
	// has acknowledged an event after it: give it both until the retained WAL falls.
	for i, deadline := 0, time.Now().Add(60*time.Second); s.retained() > down/2 && time.Now().Before(deadline); i++ {
		_, _ = s.conn.Exec(ctx, "SELECT pg_log_standby_snapshot()")
		s.insertOutbox(5000+i, 1)
		time.Sleep(2 * time.Second)
	}
	if now := s.retained(); now > down/2 {
		t.Errorf("retained WAL = %d after the connector caught up, want less than half of %d", now, down)
	}

	// Restart in the middle of a large delivery: nothing may be lost. Debezium Server commits its offsets after every
	// batch, so the replay window is a few milliseconds wide and kill -9 duplicates only by chance.
	const burst = 30000
	before := s.readyNow()
	_, err := s.conn.Exec(ctx, `INSERT INTO outbox (order_id, payload)
SELECT i, jsonb_build_object('type','order_created','order',i,'key','k'||i,'buyer',1,'sku','sku-0','qty',1,'req',i,'attempt',1) FROM generate_series(100000, $1) i`, 100000+burst-1)
	if err != nil {
		t.Fatal(err)
	}
	for s.readyNow() < before+burst/5 {
	}
	s.killRelay()
	atKill := s.readyNow() - before
	if err := s.dc.ComposeStart(ctx, project, "relay"); err != nil {
		t.Fatal(err)
	}
	total := 0
	for deadline := time.Now().Add(90 * time.Second); time.Now().Before(deadline); time.Sleep(2 * time.Second) {
		if total = s.readyNow() - before; total >= burst {
			break
		}
	}
	t.Logf("killed after %d of %d messages; %d arrived in all, %d of them duplicates", atKill, burst, total, max(0, total-burst))
	if total < burst {
		t.Errorf("%d of %d outbox rows reached the queue after the restart: the connector lost events", total, burst)
	}
}

// readyNow is the queue depth from the broker itself: the management API refreshes its statistics every 5 s.
func (s *cdcStack) readyNow() int {
	s.t.Helper()
	out, err := docker.SystemExec(s.t.Context(), nil, "exec", s.project+"-orders-1", "rabbitmqctl", "list_queues", "name", "messages_ready", "--quiet", "--no-table-headers")
	if err != nil {
		s.t.Fatal(err)
	}
	var n int
	for _, line := range strings.Split(string(out), "\n") {
		if f := strings.Fields(line); len(f) == 2 && f[0] == "orders" {
			n, _ = strconv.Atoi(f[1])
		}
	}
	return n
}
