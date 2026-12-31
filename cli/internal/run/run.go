package run

import (
	"bytes"
	"cmp"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"maps"
	"net/http"
	"sync"
	"time"

	"github.com/HdrHistogram/hdrhistogram-go"
	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgconn"

	"github.com/chinmay29hub/failcraft/cli/internal/engine"
	"github.com/chinmay29hub/failcraft/cli/internal/faults"
	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
	"github.com/chinmay29hub/failcraft/cli/internal/loadgen"
)

const (
	// AdvisoryLockID is the Postgres advisory lock a run, and the calibration benchmarks, hold on the stack.
	AdvisoryLockID = 727274
	maxPlans       = 200_000
	startDelay     = 100 * time.Millisecond
	drainEvery     = 100 * time.Millisecond
	cleanupMax     = 2 * time.Minute // faults.Executor.Cleanup: a Compose unpause and start
	lockMax        = 10 * time.Second
	resetMax       = 30 * time.Second
	postRetryMax   = 20 * time.Second
	gaugeMax       = 5 * time.Second
)

// drainMax is how long a backlog of abandoned checkouts may take to work off; tests shorten it.
var drainMax = 60 * time.Second

const settleMax = 30 * time.Second

var errNoCheckouts = errors.New("no checkout replica is ready")

// restartHint is the next step when the stack is stuck.
const restartHint = "run `failcraft down` then `failcraft up`"

// Endpoints are base URLs. Fakepay is "" when the design has no payment box.
type Endpoints struct {
	LB        string
	Entry     string
	Origin    string
	Checkouts []string
	Jobs      []JobEndpoint
	Gates     []JobEndpoint
	Fakepay   string
	// ListCheckouts lists the ready checkout replicas (Kubernetes, where pods come and go); nil means Checkouts
	// is fixed. When set, a run lists them at reset time (into Checkouts), at every bucket and when it settles.
	ListCheckouts func(ctx context.Context) ([]string, error)
}

type Deps struct {
	Engine     *engine.Engine
	DB         *pgx.Conn                                             // superuser, direct to the published Postgres port (not through Toxiproxy)
	PoolGauges func(ctx context.Context) (map[string]float64, error) // extra gauges of a pooler in front of the store (ProxySQL)
	MySQL      *flashsale.MySQLClient                                // set instead of DB when the store is MySQL-wire; the run needs no pgx connection then
	Endpoints  Endpoints
	Design     flashsale.Design
	Env        engine.Environment
	HTTP       *http.Client
	Async      *AsyncStores
	Faults     *faults.Executor // nil: the stack cannot inject faults
	// SettleMax bounds the wait for async work and payments after the load; 0 is 30 s. A store pod killed
	// mid-run on Kubernetes can leave its clients waiting about two minutes for their connections.
	SettleMax   time.Duration
	KubeMetrics func(ctx context.Context) (KubeMetrics, error)
	// Reconnect opens a fresh superuser connection. A kill or restart of the stock store drops DB (pgx does not
	// reconnect) and with it the advisory lock; nil means a dropped DB fails the run.
	Reconnect func(ctx context.Context) (*pgx.Conn, error)
}

type Options struct {
	Request   []byte
	Gen       loadgen.Config
	OnPlanned func(int) // optional notification of the number of scheduled requests
	Profile   *engine.Profile
	Warn      func(string)
}

// Publisher receives RunUpdate JSON values as the run goes.
type Publisher func(updates []json.RawMessage)

var ErrBusy = errors.New("another run is in progress on this stack")

// Execute runs one real run: lock, schedule, reset, send, settle, judge, and build the run file. A run that
// fails (generator behind, overload, cancelled) publishes an error and returns no run file.
func Execute(ctx context.Context, d Deps, o Options, pub Publisher) (engine.RunFile, []engine.LedgerEntry, error) {
	rf, ledger, err := execute(ctx, d, o, pub)
	switch {
	case err == nil:
	case ctx.Err() != nil:
		pub([]json.RawMessage{Error("cancelled")})
		return engine.RunFile{}, nil, ctx.Err()
	default:
		pub([]json.RawMessage{Error(err.Error())})
	}
	return rf, ledger, err
}

func execute(ctx context.Context, d Deps, o Options, pub Publisher) (engine.RunFile, []engine.LedgerEntry, error) {
	// Reject invalid fault timelines before connecting or resetting the stack.
	var req engine.RunRequest
	if err := json.Unmarshal(o.Request, &req); err != nil {
		return engine.RunFile{}, nil, fmt.Errorf("run request: %w", err)
	}
	var params struct {
		Scenario json.RawMessage `json:"scenario"`
	}
	if err := json.Unmarshal(req.Params, &params); err != nil || len(params.Scenario) == 0 {
		return engine.RunFile{}, nil, errors.New("run request: params.scenario is missing")
	}
	fs, err := faults.FromScenario(params.Scenario)
	if err != nil {
		return engine.RunFile{}, nil, err
	}
	if d.Faults != nil && d.Faults.Kube != nil { // the design's chaos boxes run on the timeline too
		chaos, err := flashsale.ChaosOf(d.Design)
		if err != nil {
			return engine.RunFile{}, nil, err
		}
		fs = append(fs, faults.FromChaos(chaos)...)
		rollouts, err := faults.FromRollouts(d.Design)
		if err != nil {
			return engine.RunFile{}, nil, err
		}
		fs = append(fs, rollouts...)
	}
	if len(fs) > 0 {
		if d.Faults == nil {
			return engine.RunFile{}, nil, errors.New("faults: this stack has no fault proxy to inject through")
		}
		if err := faults.Validate(fs, d.Faults.Targets, d.Faults.Caps()); err != nil {
			return engine.RunFile{}, nil, fmt.Errorf("the scenario's faults cannot run on this stack: %w", err)
		}
	}

	// 1. Lock. The lock belongs to the connection, so it dies with the CLI.
	// A connection this run reopened (the one in Deps was dropped by an earlier run's kill) is closed at the end.
	var reopened *pgx.Conn
	defer func() {
		if reopened != nil {
			_ = reopened.Close(context.WithoutCancel(ctx))
		}
	}()
	reopen := func() error {
		if reopened != nil {
			_ = reopened.Close(context.WithoutCancel(ctx))
		}
		c, err := d.Reconnect(ctx)
		if err != nil {
			return fmt.Errorf("reconnect to postgres: %w", err)
		}
		reopened, d.DB = c, c
		return nil
	}
	if d.MySQL == nil && d.DB.IsClosed() && d.Reconnect != nil {
		if err := reopen(); err != nil {
			return engine.RunFile{}, nil, err
		}
	}
	lock := func() error {
		var locked bool
		lctx, cancel := context.WithTimeout(ctx, lockMax)
		defer cancel()
		if d.MySQL != nil {
			ok, err := d.MySQL.Lock(lctx)
			if err != nil {
				return fmt.Errorf("lock the stack: %w", err)
			}
			if !ok {
				return ErrBusy
			}
			return nil
		}
		if err := d.DB.QueryRow(lctx, "SELECT pg_try_advisory_lock($1)", AdvisoryLockID).Scan(&locked); err != nil {
			// CockroachDB has no advisory locks (undefined function or unimplemented feature): the run goes ahead unlocked.
			if pgErr, ok := errors.AsType[*pgconn.PgError](err); ok && (pgErr.Code == "42883" || pgErr.Code == "0A000") {
				return nil
			}
			return fmt.Errorf("lock the stack: %w", err)
		}
		if !locked {
			return ErrBusy
		}
		return nil
	}
	if err := lock(); err != nil {
		return engine.RunFile{}, nil, err
	}
	defer func() {
		if d.MySQL != nil {
			d.MySQL.Unlock(ctx)
			return
		}
		_, _ = d.DB.Exec(context.WithoutCancel(ctx), "SELECT pg_advisory_unlock($1)", AdvisoryLockID)
	}()

	// 2. Schedule.
	sched, err := d.Engine.Schedule(ctx, o.Request)
	if err != nil {
		return engine.RunFile{}, nil, err
	}
	if len(sched.Plans) > maxPlans {
		return engine.RunFile{}, nil, fmt.Errorf("the scenario plans %d buyers; the limit is %d", len(sched.Plans), maxPlans)
	}
	if o.OnPlanned != nil {
		planned := len(sched.Plans)
		for _, plan := range sched.Plans {
			if plan.DoubleClickNs != nil {
				planned++
			}
		}
		o.OnPlanned(planned)
	}
	gen := o.Gen
	if gen.Target == "" {
		gen.Target = d.Endpoints.Entry
		if gen.Target == "" {
			gen.Target = d.Endpoints.LB
		}
	}
	if gen.Origin == "" {
		gen.Origin = d.Endpoints.Origin
	}
	gen.ClientTimeout = time.Duration(sched.TimeoutNs)         //nolint:gosec // at most 2^53-1
	gen.End = time.Duration(req.DurationMS) * time.Millisecond //nolint:gosec // validated by the engine

	// 3. Reset, on a stack put back first: no leftover fault, no work of an earlier run still in flight.
	if err := d.recover(ctx); err != nil {
		return engine.RunFile{}, nil, err
	}
	// A store pod killed on Kubernetes stalls job resets for about two minutes: SettleMax's budget applies here too.
	resetLimit := max(resetMax, d.SettleMax)
	rctx, cancelReset := context.WithTimeout(ctx, resetLimit)
	err = d.resetStack(rctx, params.Scenario, req.Seed)
	cancelReset()
	if err != nil {
		if ctx.Err() == nil && errors.Is(err, context.DeadlineExceeded) {
			return engine.RunFile{}, nil, fmt.Errorf("reset: the database did not answer within %s (%s)", resetLimit, restartHint)
		}
		return engine.RunFile{}, nil, err
	}
	var offset time.Duration
	if d.MySQL != nil {
		offset, err = d.MySQL.ClockOffset(ctx)
	} else {
		offset, err = flashsale.ClockOffset(ctx, d.DB)
	}
	if err != nil {
		return engine.RunFile{}, nil, err
	}

	// 4. Start.
	if err := d.startJobs(ctx); err != nil {
		return engine.RunFile{}, nil, err
	}
	t0 := time.Now().Add(startDelay)
	if err := d.startGates(ctx, t0); err != nil {
		return engine.RunFile{}, nil, err
	}
	buyers, store := first(d.Design, "buyers"), flashsale.StoreBoxID(d.Design)
	bucketNs := uint64(req.Options.BucketMS) * uint64(time.Millisecond)
	if bucketNs == 0 {
		bucketNs = 100 * uint64(time.Millisecond)
	}
	// The gauges use their own connection: a timed-out query closes the connection it runs on, and the run's
	// advisory lock lives on d.DB. The collector runs one gauge query at a time, so gaugeDB is never shared.
	var gaugeCfg *pgx.ConnConfig
	if d.MySQL == nil {
		gaugeCfg = d.DB.Config().Copy()
	}
	var gaugeDB *pgx.Conn
	var col *Collector
	var lastDead int
	var skus []string
	if d.Async != nil {
		skus, err = scenarioSKUs(params.Scenario)
		if err != nil {
			return engine.RunFile{}, nil, err
		}
	}
	drains := make([]string, 0, len(d.Endpoints.Jobs)+len(d.Endpoints.Gates))
	for _, job := range d.Endpoints.Jobs {
		drains = append(drains, job.URL)
	}
	for _, gate := range d.Endpoints.Gates {
		drains = append(drains, gate.URL)
	}
	bots := first(d.Design, "bots")
	var botBuyers map[uint32]bool
	if bots != "" {
		botBuyers = make(map[uint32]bool)
		for _, plan := range sched.Plans {
			if plan.Bot {
				botBuyers[plan.Buyer] = true
			}
		}
	}
	defer func() {
		if gaugeDB != nil {
			_ = gaugeDB.Close(context.WithoutCancel(ctx))
		}
	}()
	col = NewCollector(CollectorConfig{
		BuyersBox: buyers, BotsBox: bots, BotBuyers: botBuyers, Checkouts: d.Endpoints.Checkouts, Drains: drains,
		ListCheckouts: d.Endpoints.ListCheckouts, BucketNs: bucketNs, HTTP: d.HTTP,
		KubeMetrics: d.KubeMetrics,
		DBGauges: func(ctx context.Context) (map[string]float64, error) {
			ctx, cancel := context.WithTimeout(ctx, gaugeMax) // only a hung database ever reaches this
			defer cancel()
			if d.MySQL != nil { // database/sql pools its connections: the gauge queries never touch the lock's
				values, err := d.MySQL.Gauges(ctx, store)
				if err == nil && d.PoolGauges != nil {
					var extra map[string]float64
					if extra, err = d.PoolGauges(ctx); err == nil {
						maps.Copy(values, extra)
					}
				}
				return values, err
			}
			if gaugeDB == nil || gaugeDB.IsClosed() {
				c, err := pgx.ConnectConfig(ctx, gaugeCfg.Copy())
				if err != nil {
					return nil, err
				}
				gaugeDB = c
			}
			values, err := flashsale.Gauges(ctx, gaugeDB, store)
			if err == nil && d.Async != nil {
				err = d.Async.gauges(ctx, gaugeDB, values, skus, &lastDead, col.Add)
			}
			return values, err
		},
	})
	publishBucket := func(b engine.BucketSnapshot) {
		pub([]json.RawMessage{Progress(b.EndNs, col.Completed()), Metrics([]engine.BucketSnapshot{b})})
	}
	tickCtx, stopTicks := context.WithCancel(ctx)
	defer stopTicks()
	var ticks sync.WaitGroup
	ticks.Go(func() {
		if sleepUntil(tickCtx, t0.Add(time.Duration(bucketNs))) != nil { //nolint:gosec // 100 ms buckets
			return
		}
		tk := time.NewTicker(time.Duration(bucketNs)) //nolint:gosec // see above
		defer tk.Stop()
		for {
			elapsed := uint64(max(time.Since(t0), 0)) //nolint:gosec // clamped at 0
			for next := col.nextEnd(bucketNs); next <= elapsed; next = col.nextEnd(bucketNs) {
				if b, ok := col.Tick(tickCtx, next); ok {
					publishBucket(b)
				}
			}
			select {
			case <-tickCtx.Done():
				return
			case <-tk.C:
			}
		}
	})
	// Faults run from t0. They end with the load: whatever is still in effect is reverted, and Cleanup puts the
	// stack back, before the settle and the database snapshot, which need Postgres and Toxiproxy healthy.
	var applied []engine.AppliedFault
	finishFaults := func() error { return nil }
	if len(fs) > 0 {
		faultCtx, stopFaults := context.WithCancel(ctx)
		executor := *d.Faults
		if d.Async != nil && d.Async.kv() != nil {
			if d.Async.Valkey != nil { // only Valkey and Redis fail over
				executor.Valkey = d.Async.Valkey
			}
			executor.SKUs = skus
		}
		executor.Counter = col.Add
		var fw sync.WaitGroup
		fw.Go(func() { applied = executor.Run(faultCtx, t0, fs) })
		var once sync.Once
		var cleanErr error
		finishFaults = func() error {
			once.Do(func() {
				stopFaults()
				fw.Wait()
				cctx, cancel := context.WithTimeout(context.WithoutCancel(ctx), max(cleanupMax, d.SettleMax))
				defer cancel()
				cleanErr = d.Faults.Cleanup(cctx)
			})
			return cleanErr
		}
		defer func() { _ = finishFaults() }()
	}
	res, runErr := loadgen.Run(ctx, sched.Plans, gen, t0, col.Observe)
	if err := finishFaults(); err != nil && runErr == nil {
		runErr = fmt.Errorf("undo the faults: %w", err)
	}

	// 5. Settle: a checkout or payment still in flight (its client may have given up) would change the final
	// state, and an order inserted after the snapshot would leave an orphan capture.
	var unsettledPayments uint64
	if runErr == nil {
		limit := cmp.Or(d.SettleMax, settleMax)
		runErr = d.waitForJobs(ctx, limit)
		if runErr == nil {
			unsettledPayments, runErr = d.settle(ctx, limit)
		}
	}
	stopTicks()
	ticks.Wait()
	col.Wait()
	if runErr != nil {
		return engine.RunFile{}, nil, runErr
	}
	// A kill or restart of the store drops the direct connection and the lock with it: reopen both. Nothing ran
	// on d.DB during the load (the gauges have their own connection), so ask it whether it is still alive.
	pctx, cancelPing := context.WithTimeout(ctx, lockMax)
	var alive bool
	if d.MySQL != nil {
		alive = d.MySQL.Ping(pctx) == nil
	} else {
		alive = d.DB.Ping(pctx) == nil
	}
	cancelPing()
	if !alive && d.Reconnect != nil {
		if err := reopen(); err != nil {
			return engine.RunFile{}, nil, err
		}
		if err := lock(); err != nil {
			return engine.RunFile{}, nil, err
		}
	}
	end := uint64(max(time.Since(t0), 0)) //nolint:gosec // clamped at 0
	if b, ok := col.Tick(ctx, end); ok {
		publishBucket(b)
	}
	col.Wait()

	// 6. Summary.
	db, err := d.queryStockSnapshot(ctx, params.Scenario, t0, offset)
	if err != nil {
		return engine.RunFile{}, nil, err
	}
	var payments []engine.PaymentRecord
	if d.Endpoints.Fakepay != "" {
		if payments, err = d.payments(ctx, t0, offset); err != nil {
			return engine.RunFile{}, nil, err
		}
	}
	if d.Async == nil {
		db, payments = foldLostAcks(db, payments, res.Ledger, res.SKUByReq)
	}
	buckets := col.Buckets()
	summary, err := d.Engine.RealSummary(ctx, engine.RealRunInput{
		Request: req, DurationNs: end, Buckets: buckets, Ledger: res.Ledger, DB: db, Payments: payments,
	})
	if err != nil {
		return engine.RunFile{}, nil, err
	}

	// 7. Run file.
	env := d.Env
	rf := engine.RunFile{
		SchemaVersion: 1, Mode: "real", Request: req, Summary: summary, Buckets: buckets, Environment: &env,
		LedgerSummary: ledgerSummary(res),
	}
	rf.LedgerSummary.UnsettledPayments = unsettledPayments
	if applied != nil {
		rf.LedgerSummary.Faults = applied
	}
	publishResult(ctx, d.Engine.Run, o, &rf, pub)
	return rf, res.Ledger, nil
}

func first(d flashsale.Design, kind string) string {
	if ids := d.IDsOfKind(kind); len(ids) > 0 {
		return ids[0]
	}
	return ""
}

// nextEnd is the end of the bucket after the last closed one.
func (c *Collector) nextEnd(bucketNs uint64) uint64 {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.last + bucketNs
}

func ledgerSummary(res loadgen.Result) *engine.LedgerSummary {
	outcomes := map[string]uint64{}
	h := hdrhistogram.New(1, histMaxNs, histSigFigs)
	for _, e := range res.Ledger {
		outcomes[e.Outcome]++
		record(h, int64(e.DoneNs)-int64(e.IntendedNs)) //nolint:gosec // schedule nanoseconds are at most 2^53-1
	}
	return &engine.LedgerSummary{
		Planned: uint64(res.Planned), Sent: uint64(res.Sent), SkippedAfterEnd: uint64(res.SkippedAfterEnd), //nolint:gosec // counts
		Outcomes: outcomes, MaxLagNs: uint64(res.MaxLag), //nolint:gosec // never negative
		Latency: Summary(h),
		Faults:  []engine.AppliedFault{},
	}
}

// checkouts is the checkout replicas as of now.
func (d Deps) checkouts(ctx context.Context) ([]string, error) {
	if d.Endpoints.ListCheckouts == nil {
		return append([]string{}, d.Endpoints.Checkouts...), nil
	}
	l, err := d.Endpoints.ListCheckouts(ctx)
	if err != nil {
		return nil, fmt.Errorf("list the checkout replicas: %w", err)
	}
	if len(l) == 0 {
		return nil, fmt.Errorf("%w (%s)", errNoCheckouts, restartHint)
	}
	return l, nil
}

func (d Deps) post(ctx context.Context, url string, body []byte) error {
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, url, bytes.NewReader(body))
	if err != nil {
		return err
	}
	req.Header.Set("Content-Type", "application/json")
	resp, err := d.HTTP.Do(req)
	if err != nil {
		return fmt.Errorf("reset %s: %w", url, err)
	}
	defer func() { _ = resp.Body.Close() }()
	_, _ = io.Copy(io.Discard, io.LimitReader(resp.Body, 64<<10))
	if resp.StatusCode < 200 || resp.StatusCode >= 300 {
		return fmt.Errorf("reset %s: status %d", url, resp.StatusCode)
	}
	return nil
}

// postRetry repeats a reset for a few seconds: a job pod whose broker was just replaced answers 503 until it has
// reconnected, and a reset is safe to repeat. A store pod killed on Kubernetes leaves Toxiproxy dialing it for
// about two minutes and its pods' brokers unreachable meanwhile, so the window is at least SettleMax (3 min there).
func (d Deps) postRetry(ctx context.Context, url string, body []byte) error {
	end := time.Now().Add(max(postRetryMax, d.SettleMax))
	for {
		err := d.post(ctx, url, body)
		if err == nil || time.Now().After(end) {
			return err
		}
		select {
		case <-ctx.Done():
			return err
		case <-time.After(time.Second):
		}
	}
}

type fakepaySnapshot struct {
	Payments []struct {
		ID      string `json:"id"`
		Order   uint64 `json:"order"`
		Buyer   uint32 `json:"buyer"`
		Key     string `json:"key"`
		Status  string `json:"status"`
		Created int64  `json:"created_unix_ns"`
	} `json:"payments"`
	Inflight  int    `json:"inflight"`
	Scheduled uint64 `json:"scheduled"`
}

// snapshot reads GET <base>/admin/snapshot of a checkout replica ({"inflight"}) or fakepay (also "payments").
func (d Deps) snapshot(ctx context.Context, base string) (s fakepaySnapshot, err error) {
	err = d.readAdmin(ctx, base, "snapshot", &s)
	return s, err
}

func (d Deps) readAdmin(ctx context.Context, base, endpoint string, value any) error {
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, base+"/admin/"+endpoint, nil)
	if err != nil {
		return err
	}
	resp, err := d.HTTP.Do(req)
	if err != nil {
		return fmt.Errorf("%s %s: %w", endpoint, base, err)
	}
	defer func() { _ = resp.Body.Close() }()
	if resp.StatusCode == http.StatusNotFound {
		return fmt.Errorf("%s %s: stack images are older than this CLI; re-run `failcraft up`", endpoint, base)
	}
	if resp.StatusCode != http.StatusOK {
		return fmt.Errorf("%s %s: status %d", endpoint, base, resp.StatusCode)
	}
	if err := json.NewDecoder(io.LimitReader(resp.Body, 64<<20)).Decode(value); err != nil {
		return fmt.Errorf("%s %s: %w", endpoint, base, err)
	}
	return nil
}

// Drain waits for abandoned in-flight requests before calibration.
func (d Deps) Drain(ctx context.Context) error {
	return d.drain(ctx, drainMax)
}

// Recovery only drains in-flight requests; reset cancels the previous run's scheduled work.
func (d Deps) drain(ctx context.Context, limit time.Duration) error {
	_, err := d.waitForPayments(ctx, limit, false)
	return err
}

// settle lets slow scheduled work remain pending, but never snapshots active HTTP requests.
func (d Deps) settle(ctx context.Context, limit time.Duration) (uint64, error) {
	return d.waitForPayments(ctx, limit, d.Endpoints.Fakepay != "")
}

func (d Deps) waitForPayments(ctx context.Context, limit time.Duration, includeBackground bool) (uint64, error) {
	deadline := time.Now().Add(limit)
	var recoverBy time.Time
	for {
		checkouts, err := d.checkouts(ctx)
		if errors.Is(err, errNoCheckouts) {
			// A failover leaves every pod unready until the database is back: wait for it, then count the limit from there.
			if recoverBy.IsZero() {
				recoverBy = time.Now().Add(cleanupMax)
			}
			if time.Now().Before(recoverBy) {
				if err := sleepFor(ctx, time.Second); err != nil {
					return 0, err
				}
				deadline = time.Now().Add(limit)
				continue
			}
		}
		if err != nil {
			return 0, err
		}
		services := checkouts
		pay := d.Endpoints.Fakepay
		if pay != "" {
			services = append(services, pay)
		}
		busy, inflight := "", 0
		var unsettled uint64
		for i, u := range services {
			s, err := d.snapshot(ctx, u)
			if err != nil {
				return 0, err
			}
			if s.Inflight > 0 {
				busy, inflight = u, s.Inflight
				break
			}
			if !includeBackground {
				continue
			}
			if i == len(checkouts) {
				unsettled += s.Scheduled
			} else {
				var bg struct {
					Outstanding uint64 `json:"outstanding"`
				}
				if err := d.readAdmin(ctx, u, "background", &bg); err != nil {
					return 0, err
				}
				unsettled += bg.Outstanding
			}
		}
		if inflight == 0 && unsettled == 0 {
			return 0, nil
		}
		remaining := time.Until(deadline)
		if remaining <= 0 {
			if inflight > 0 {
				return 0, fmt.Errorf("%s still has %d requests in flight after %s; "+restartHint, busy, inflight, limit)
			}
			return unsettled, nil
		}
		if err := sleepFor(ctx, min(drainEvery, remaining)); err != nil {
			return 0, err
		}
	}
}

// recover puts the stack back before a run. Faults a killed CLI left in effect (a paused store, a toxic) are
// undone: the caller holds the stack's lock, so they belong to no live run. Then leftover work drains.
func (d Deps) recover(ctx context.Context) error {
	if d.Faults != nil {
		cctx, cancel := context.WithTimeout(ctx, cleanupMax)
		err := d.Faults.Cleanup(cctx)
		cancel()
		if err != nil {
			return fmt.Errorf("undo leftover faults: %w", err)
		}
	}
	return d.drain(ctx, drainMax)
}

func (d Deps) payments(ctx context.Context, t0 time.Time, offset time.Duration) ([]engine.PaymentRecord, error) {
	s, err := d.snapshot(ctx, d.Endpoints.Fakepay)
	if err != nil {
		return nil, err
	}
	out := make([]engine.PaymentRecord, 0, len(s.Payments))
	for _, p := range s.Payments {
		ns := p.Created - t0.UnixNano() - offset.Nanoseconds()
		out = append(out, engine.PaymentRecord{ID: p.ID, Order: p.Order, Buyer: p.Buyer, Key: p.Key, Status: p.Status, CreatedNs: uint64(max(ns, 0))}) //nolint:gosec // clamped at 0
	}
	return out, nil
}

func sleepUntil(ctx context.Context, t time.Time) error { return sleepFor(ctx, time.Until(t)) }

func sleepFor(ctx context.Context, d time.Duration) error {
	tm := time.NewTimer(d)
	defer tm.Stop()
	select {
	case <-ctx.Done():
		return ctx.Err()
	case <-tm.C:
		return nil
	}
}
