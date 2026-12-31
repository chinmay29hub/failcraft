package main

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io/fs"
	"net/http"
	"os"
	"os/signal"
	"path/filepath"
	"regexp"
	"slices"
	"strings"
	"sync"
	"syscall"
	"text/tabwriter"
	"time"

	"github.com/jackc/pgx/v5"
	"github.com/spf13/cobra"

	"github.com/chinmay29hub/failcraft/cli/internal/assets"
	"github.com/chinmay29hub/failcraft/cli/internal/calibrate"
	"github.com/chinmay29hub/failcraft/cli/internal/docker"
	"github.com/chinmay29hub/failcraft/cli/internal/engine"
	"github.com/chinmay29hub/failcraft/cli/internal/faults"
	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
	"github.com/chinmay29hub/failcraft/cli/internal/images"
	"github.com/chinmay29hub/failcraft/cli/internal/loadgen"
	realrun "github.com/chinmay29hub/failcraft/cli/internal/run"
	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

const servicePort = 8080

var seedArgRE = regexp.MustCompile(`^[0-9a-f]{1,16}$`)

// deps connects to the stack that is up, on its target.
func (a *app) deps(ctx context.Context, sim string) (realrun.Deps, stack.State, func(), error) {
	home, err := stack.Home()
	if err != nil {
		return realrun.Deps{}, stack.State{}, nil, err
	}
	st, err := stack.LoadState(home, sim)
	if err != nil || st.Target != "k8s" {
		return a.stackDeps(ctx, sim) // it reports a missing or broken stack.json
	}
	deps, closeDB, err := a.kubeStackDeps(ctx, st)
	return deps, st, closeDB, err
}

// firstID is the id of the design's first box of kind, or "".
func firstID(d flashsale.Design, kind string) string {
	if v := d.IDsOfKind(kind); len(v) > 0 {
		return v[0]
	}
	return ""
}

// stackDeps connects to a running stack: its database, load balancer, checkout replicas and payment box.
func (a *app) stackDeps(ctx context.Context, sim string) (deps realrun.Deps, st stack.State, closeDB func(), err error) {
	home, err := stack.Home()
	if err != nil {
		return deps, st, nil, err
	}
	if st, err = stack.LoadState(home, sim); errors.Is(err, stack.ErrNoStack) {
		return deps, st, nil, fmt.Errorf("no stack is up: run `failcraft up %s`", sim)
	} else if err != nil {
		return deps, st, nil, err
	}
	// This path unpauses and starts containers: never in a project that is not failcraft's (a stack.json from
	// before the prefix rule, or edited by hand).
	if err := stack.CheckProject(st.Project); err != nil {
		return deps, st, nil, exitError{code: 2, err: fmt.Errorf("stack.json: %w", err)}
	}
	d, err := flashsale.ParseDesign(st.Design)
	if err != nil {
		return deps, st, nil, err
	}
	var own *flashsale.OwnPostgres // the DSN is checked again, as on up (D6)
	if st.OwnPostgres != "" {
		o, err := flashsale.ParseOwnPostgres(ctx, st.OwnPostgres, a.lookup)
		if err != nil {
			return deps, st, nil, ownExit(err)
		}
		own = &o
	}
	var ownMy *flashsale.OwnMySQL
	if st.OwnMySQL != "" {
		o, err := flashsale.ParseOwnMySQL(ctx, st.OwnMySQL, a.lookup)
		if err != nil {
			return deps, st, nil, ownExit(err)
		}
		ownMy = &o
	}
	dc := a.docker.In(stack.Dir(home, sim))
	cs, err := dc.ComposePs(ctx, st.Project)
	if err != nil {
		return deps, st, nil, err
	}
	var fx *faults.Executor
	if api, ok := stack.Endpoints(cs)[flashsale.ToxiproxyService][flashsale.ToxiproxyAPIPort]; ok {
		fx = &faults.Executor{Toxi: &faults.Toxiproxy{Base: "http://" + api}, Docker: dc, Project: st.Project, Targets: faults.TargetsFor(d, own != nil || ownMy != nil)}
	}
	// A CLI killed during a fault run can leave a target paused or stopped, and connecting to a paused Postgres
	// hangs. Undo the faults before connecting; Execute undoes them again under the stack's lock, toxics included.
	undone := false
	if fx != nil && leftoverFault(cs, fx.Targets) {
		cctx, cancel := context.WithTimeout(ctx, 2*time.Minute)
		err := fx.Cleanup(cctx)
		cancel()
		if err != nil {
			return deps, st, nil, fmt.Errorf("undo leftover faults: %w", err)
		}
		if cs, err = dc.ComposePs(ctx, st.Project); err != nil {
			return deps, st, nil, err
		}
		undone = true
	}
	eps := stack.Endpoints(cs)
	url := func(svc string) (string, error) {
		hp, ok := eps[svc][servicePort]
		if !ok {
			return "", fmt.Errorf("%s has no published port: is the stack up? run `failcraft up %s`", svc, sim)
		}
		return "http://" + hp, nil
	}
	ids := func(kind string) string { return firstID(d, kind) }
	ep := realrun.Endpoints{}
	if ep.LB, err = url(ids("load_balancer")); err != nil {
		return deps, st, nil, err
	}
	checkout := ids("checkout")
	replicaRE := regexp.MustCompile("^" + regexp.QuoteMeta(checkout) + `-\d+$`)
	for _, svc := range slices.Sorted(func(yield func(string) bool) {
		for s := range eps {
			if replicaRE.MatchString(s) && !yield(s) {
				return
			}
		}
	}) {
		u, err := url(svc)
		if err != nil {
			return deps, st, nil, err
		}
		ep.Checkouts = append(ep.Checkouts, u)
	}
	if len(ep.Checkouts) == 0 {
		return deps, st, nil, fmt.Errorf("no checkout replica is published: is the stack up? run `failcraft up %s`", sim)
	}
	if err := admissionRunEndpoints(d, &ep, url); err != nil {
		return deps, st, nil, err
	}
	if pay := ids("payment"); pay != "" {
		if ep.Fakepay, err = url(pay); err != nil {
			return deps, st, nil, err
		}
	}
	pg := flashsale.StoreBoxID(d)
	store, _ := d.Box(pg)
	pgPort := flashsale.StorePort(store)
	if flashsale.IsMySQLWire(store) { // a MySQL-wire store: no pgx connection, no async stores (Unsupported() keeps them out)
		return a.mysqlDeps(ctx, d, st, own, ownMy, ep, eps, fx, store, sim)
	}
	adminDSN := func(hp string) string { return flashsale.StoreAdminDSN(store, hp, st.Secrets) }
	var conn *pgx.Conn
	switch {
	case own != nil: // the store is never killed, so there is nothing to reconnect to
		if conn, err = flashsale.ConnectOwn(ctx, *own); err != nil {
			return deps, st, nil, ownExit(err)
		}
	case undone: // a store started again needs a moment, and may be published on another port
		if conn, err = reconnectPG(ctx, dc, st.Project, pg, pgPort, adminDSN); err != nil {
			return deps, st, nil, fmt.Errorf("connect to postgres: %w", err)
		}
	default:
		hp, ok := eps[pg][pgPort]
		if !ok {
			return deps, st, nil, fmt.Errorf("postgres %q has no published port: is the stack up? run `failcraft up %s`", pg, sim)
		}
		if conn, err = pgx.Connect(ctx, adminDSN(hp)); err != nil {
			return deps, st, nil, fmt.Errorf("connect to postgres: %w", err)
		}
	}
	eng, err := a.eng(ctx)
	if err != nil {
		_ = conn.Close(ctx)
		return deps, st, nil, err
	}
	var ownVersion string
	if own != nil {
		err = conn.QueryRow(ctx, "SHOW server_version").Scan(&ownVersion)
	}
	var env engine.Environment
	var svcs []stack.Service
	if err == nil {
		if svcs, err = renderServices(d, st, own, nil); err == nil {
			env, err = realrun.CaptureEnvironment(ctx, a.docker, svcs, version, ownVersion)
		}
	}
	if err != nil {
		_ = conn.Close(ctx)
		return deps, st, nil, err
	}
	deps = realrun.Deps{Engine: eng, DB: conn, Endpoints: ep, Design: d, Env: env, HTTP: &http.Client{Timeout: 10 * time.Second}}
	if own == nil {
		deps.Async, deps.Endpoints.Jobs, err = asyncRunDeps(d, svcs, eps, st.Secrets, fx)
		if err != nil {
			_ = conn.Close(ctx)
			return deps, st, nil, err
		}
		deps.Reconnect = func(ctx context.Context) (*pgx.Conn, error) {
			return reconnectPG(ctx, dc, st.Project, pg, pgPort, adminDSN)
		}
	}
	if fx != nil && own == nil && flashsale.PostgresReplicas(store) > 0 {
		if hp, ok := eps[pg][pgPort]; ok {
			fx.PGOrders = func(ctx context.Context) (int64, error) { return countOrders(ctx, adminDSN(hp)) }
		}
	}
	deps.Faults = fx
	return deps, st, func() { _ = conn.Close(context.WithoutCancel(ctx)) }, nil
}

func admissionRunEndpoints(d flashsale.Design, ep *realrun.Endpoints, published func(string) (string, error)) error {
	for _, box := range d.Boxes {
		if !flashsale.IsAdmissionKind(box.Kind) {
			continue
		}
		u, err := published(box.ID)
		if err != nil {
			return err
		}
		ep.Gates = append(ep.Gates, realrun.JobEndpoint{Name: box.ID, URL: u})
	}
	if len(ep.Gates) == 0 {
		return nil
	}
	resolve := func(box string) (string, error) {
		if box == firstID(d, "checkout") {
			return ep.Checkouts[0], nil
		}
		return published(box)
	}
	entry := d.HTTPNext(firstID(d, "buyers"))
	var err error
	if ep.Entry, err = resolve(entry); err != nil {
		return err
	}
	if botEntry := d.HTTPNext(firstID(d, "bots")); botEntry != "" && botEntry != entry {
		ep.Origin, err = resolve(botEntry)
	}
	return err
}

// leftoverFault reports whether a fault target's container is paused or stopped: only a fault does that.
func leftoverFault(cs []docker.Container, targets map[string]faults.Target) bool {
	for _, c := range cs {
		for _, t := range targets {
			if slices.Contains(t.Services, c.Service) && c.State != "running" {
				return true
			}
		}
	}
	return false
}

// reconnectPG opens a new superuser connection after the store was killed or restarted. A restarted container
// may be published on another host port and needs a moment to accept connections, so it looks the port up
// again and retries for up to 60 s.
func reconnectPG(ctx context.Context, dc docker.Client, project, pg string, port int, dsn func(hostport string) string) (*pgx.Conn, error) {
	ctx, cancel := context.WithTimeout(ctx, 60*time.Second)
	defer cancel()
	var last error
	for {
		cs, err := dc.ComposePs(ctx, project)
		if err == nil {
			if hp, ok := stack.Endpoints(cs)[pg][port]; ok {
				var c *pgx.Conn
				if c, err = pgx.Connect(ctx, dsn(hp)); err == nil {
					return c, nil
				}
			} else {
				err = fmt.Errorf("postgres %q has no published port", pg)
			}
		}
		last = err
		select {
		case <-ctx.Done():
			return nil, last
		case <-time.After(500 * time.Millisecond):
		}
	}
}

// renderServices renders the stack's services (to name the images the run used).
func renderServices(d flashsale.Design, st stack.State, own *flashsale.OwnPostgres, ownMy *flashsale.OwnMySQL) ([]stack.Service, error) {
	table, err := images.Load()
	if err != nil {
		return nil, err
	}
	return flashsale.Services(d, flashsale.RenderOptions{Images: table, Secrets: st.Secrets, Observability: st.Observability, Own: own, OwnMySQL: ownMy})
}

// progress prints the one-line status of a run every 500 ms, from the updates the run publishes.
type progress struct {
	mu                 sync.Mutex
	planned, completed uint64
	nowNs              uint64
	ok, soldOut, errs  uint64
	p99Ns              uint64
	buyersBox          string
}

func (p *progress) publish(updates []json.RawMessage) {
	p.mu.Lock()
	defer p.mu.Unlock()
	for _, u := range updates {
		var m struct {
			Type    string                  `json:"type"`
			NowNs   uint64                  `json:"now_ns"`
			Events  uint64                  `json:"events_processed"`
			Buckets []engine.BucketSnapshot `json:"buckets"`
		}
		if json.Unmarshal(u, &m) != nil {
			continue
		}
		switch m.Type {
		case "progress":
			p.nowNs, p.completed = m.NowNs, m.Events
		case "metrics":
			for _, b := range m.Buckets {
				p.ok += b.Counters[flashsale.MetricID("requests_total", "box", p.buyersBox, "outcome", engine.OutcomeOK)]
				p.soldOut += b.Counters[flashsale.MetricID("requests_total", "box", p.buyersBox, "outcome", engine.OutcomeSoldOut)]
				p.errs += b.Counters[flashsale.MetricID("requests_total", "box", p.buyersBox, "outcome", engine.OutcomeError)] +
					b.Counters[flashsale.MetricID("requests_total", "box", p.buyersBox, "outcome", engine.OutcomeTimeout)]
				if h, ok := b.Histograms[flashsale.MetricID("latency_ns", "box", p.buyersBox)]; ok {
					p.p99Ns = h.P99Ns
				}
			}
		}
	}
}

func (p *progress) line() string {
	p.mu.Lock()
	defer p.mu.Unlock()
	return fmt.Sprintf("t=%.1fs  sent %d/%d  ok %d  sold_out %d  errors %d  p99 %s",
		float64(p.nowNs)/1e9, p.completed, p.planned, p.ok, p.soldOut, p.errs, time.Duration(p.p99Ns).Round(time.Millisecond)) //nolint:gosec // latency, far below 2^63
}

func newRunCmd(a *app) *cobra.Command {
	var scenarioArg, seed, profileArg string
	var durationMS uint64
	var maxLag time.Duration
	var asJSON, failOnCheck bool
	cmd := &cobra.Command{
		Use:   "run [sim]",
		Short: "Run the design on the stack that is up and judge the result",
		Args:  cobra.MaximumNArgs(1),
		RunE: func(cmd *cobra.Command, args []string) error {
			sim := flashsale.SimID
			if len(args) == 1 {
				sim = args[0]
			}
			if sim != flashsale.SimID {
				return exitError{code: 2, err: fmt.Errorf("unknown sim %q: only %q runs for real", sim, flashsale.SimID)}
			}
			if durationMS == 0 {
				return exitError{code: 2, err: errors.New("invalid --duration-ms 0: a run of zero length sends no requests; use at least 1")}
			}
			if maxLag < 0 {
				return exitError{code: 2, err: fmt.Errorf("invalid --max-lag %s: use a duration of at least 0", maxLag)}
			}
			if !seedArgRE.MatchString(seed) {
				return exitError{code: 2, err: fmt.Errorf("invalid --seed %q: use up to 16 lowercase hex digits", seed)}
			}
			seed = strings.Repeat("0", 16-len(seed)) + seed
			simFS, err := assets.Sim(sim)
			if err != nil {
				return err
			}
			var scenario json.RawMessage
			if scenarioArg != "" {
				scenario, err = flashsale.ResolveScenario(simFS, scenarioArg)
				if err != nil {
					return err
				}
			}
			home, err := stack.Home()
			if err != nil {
				return err
			}
			profile, err := loadPredictionProfile(simFS, home, profileArg)
			if err != nil {
				return err
			}
			ctx, stop := signal.NotifyContext(cmd.Context(), os.Interrupt, syscall.SIGTERM) // faults are undone on either
			defer stop()
			deps, st, closeDB, err := a.deps(ctx, sim)
			if err != nil {
				return err
			}
			defer closeDB()
			if scenario == nil {
				scenario, err = defaultRunScenario(simFS, deps.Design)
				if err != nil {
					return err
				}
			}
			request, err := realrun.BuildRequest(st.Design, scenario, seed, durationMS)
			if err != nil {
				return err
			}
			_, _ = fmt.Fprintf(a.errOut, "prediction profile: %s (%s)\n", profile.Name, profile.Source)
			pr := &progress{buyersBox: deps.Design.IDsOfKind("buyers")[0]}
			done := make(chan struct{})
			var tickers sync.WaitGroup
			tickers.Go(func() {
				tk := time.NewTicker(500 * time.Millisecond)
				defer tk.Stop()
				for {
					select {
					case <-done:
						return
					case <-tk.C:
						_, _ = fmt.Fprintln(a.errOut, pr.line())
					}
				}
			})
			var warnings []string
			opts := realrun.Options{
				Request: request,
				Gen:     loadgen.Config{MaxLag: maxLag},
				Profile: &profile,
				Warn:    func(msg string) { warnings = append(warnings, msg) },
				OnPlanned: func(count int) {
					pr.mu.Lock()
					defer pr.mu.Unlock()
					pr.planned = uint64(count) //nolint:gosec // count is derived from the schedule length
				},
			}
			rf, ledger, err := realrun.Execute(ctx, deps, opts, pr.publish)
			close(done)
			tickers.Wait()
			for _, warning := range warnings {
				_, _ = fmt.Fprintln(a.errOut, "warning:", warning)
			}
			if errors.Is(err, loadgen.ErrBehind) || errors.Is(err, loadgen.ErrOverload) || errors.Is(err, loadgen.ErrLedgerFull) {
				return exitError{code: 3, err: err}
			}
			// shortcut: matches the engine's message text; move to a typed engine error if the engine grows one.
			// Only the engine's validation refusal has no wrapped cause; Ctrl-C, traps and decode errors keep theirs.
			if msg, ok := strings.CutPrefix(fmt.Sprint(err), "engine schedule: "); ok && err != nil && errors.Unwrap(err) == nil {
				msg = strings.Replace(msg, "; use the flow engine for larger runs",
					": real mode sends every buyer for real, so this scenario is too big for a real run (try it in the browser with the Flow engine)", 1)
				name := scenarioArg
				if name == "" {
					name = "(default)"
				}
				return fmt.Errorf("scenario %s does not fit design %s: %s", name, st.DesignID, msg)
			}
			if err != nil {
				return err
			}
			pr.mu.Lock()
			planned := pr.planned
			pr.mu.Unlock()
			if planned == 0 { // e.g. a scenario whose sale opens after --duration-ms: every check would "pass" on nothing
				return fmt.Errorf("the run sent no requests, so it tested nothing (not saved): no buyer of this scenario reaches the sale within --duration-ms %d; raise --duration-ms", durationMS)
			}
			id, err := realrun.Save(home, rf, ledger, st.DesignID)
			if err != nil {
				return err
			}
			if asJSON {
				if err := json.NewEncoder(a.out).Encode(rf); err != nil {
					return err
				}
			} else {
				printChecks(a, rf.Summary)
				printPredictions(a, rf.Predictions)
				printSaved(a, home, id)
			}
			if failOnCheck {
				failed, err := failedChecks(rf.Summary)
				if err != nil {
					return exitError{code: 4, err: err}
				}
				if len(failed) > 0 {
					return exitError{code: 4, err: fmt.Errorf("%d correctness check(s) failed: %s", len(failed), strings.Join(failed, ", "))}
				}
			}
			return nil
		},
	}
	cmd.Flags().StringVar(&scenarioArg, "scenario", "", "scenario name or the path of a scenario file (default alibaba-2012-mini)")
	cmd.Flags().StringVar(&seed, "seed", "2a", "seed, up to 16 hex digits")
	cmd.Flags().Uint64Var(&durationMS, "duration-ms", 10000, "how long buyers keep arriving, in milliseconds")
	cmd.Flags().DurationVar(&maxLag, "max-lag", 50*time.Millisecond, "fail the run when the generator sends a request later than this")
	cmd.Flags().BoolVar(&asJSON, "json", false, "print the run file as JSON on stdout")
	cmd.Flags().BoolVar(&failOnCheck, "fail-on-check", false, "exit 4 when a correctness check fails (by default a finished run exits 0, whatever the checks say)")
	cmd.Flags().StringVar(&profileArg, "profile", "auto", "calibration profile for the prediction: auto, published, a profile name or id from failcraft calibrate, or a .json path")
	return cmd
}

func loadPredictionProfile(simFS fs.FS, home, arg string) (engine.Profile, error) {
	published, err := fs.ReadFile(simFS, "profiles/published.json")
	if err != nil {
		return engine.Profile{}, fmt.Errorf("load published profile: %w", err)
	}
	p, err := calibrate.Resolve(home, arg, published)
	if err != nil && strings.HasSuffix(arg, ".json") && !errors.Is(err, fs.ErrNotExist) { // that error names the file already
		return p, fmt.Errorf("profile %s: %w", arg, err)
	}
	return p, err
}

func printPredictions(a *app, predictions []engine.Prediction) {
	if len(predictions) == 0 {
		return
	}
	table := tabwriter.NewWriter(a.out, 0, 4, 2, ' ', 0)
	_, _ = fmt.Fprint(table, "\nMETRIC")
	var names []string
	measured := make(map[string]float64)
	columns := make([]map[string]engine.MetricAccuracy, 0, len(predictions))
	for _, p := range predictions {
		_, _ = fmt.Fprintf(table, "\tPREDICTED(%s)", p.Engine)
		column := make(map[string]engine.MetricAccuracy, len(p.Metrics))
		for _, row := range p.Metrics {
			column[row.Metric] = row
			if _, seen := measured[row.Metric]; !seen {
				names = append(names, row.Metric)
				measured[row.Metric] = row.Measured
			}
		}
		columns = append(columns, column)
	}
	_, _ = fmt.Fprint(table, "\tMEASURED")
	for _, p := range predictions {
		if len(predictions) == 1 {
			_, _ = fmt.Fprint(table, "\tACCURACY")
		} else {
			_, _ = fmt.Fprintf(table, "\tACCURACY(%s)", p.Engine)
		}
	}
	_, _ = fmt.Fprintln(table)
	for _, metric := range names {
		_, _ = fmt.Fprint(table, metric)
		for _, column := range columns {
			if row, ok := column[metric]; ok {
				_, _ = fmt.Fprintf(table, "\t%g", row.Predicted)
			} else {
				_, _ = fmt.Fprint(table, "\t—")
			}
		}
		_, _ = fmt.Fprintf(table, "\t%g", measured[metric])
		for _, column := range columns {
			if row, ok := column[metric]; ok {
				_, _ = fmt.Fprintf(table, "\t%.1f%%", row.Accuracy*100)
			} else {
				_, _ = fmt.Fprint(table, "\t—")
			}
		}
		_, _ = fmt.Fprintln(table)
	}
	_ = table.Flush()
	_, _ = fmt.Fprintln(a.out, "accuracy = 1 − |predicted − measured| / max(|predicted|, |measured|). Accuracy is reported for tracking.")
}

func printSaved(a *app, home, id string) {
	_, _ = fmt.Fprintf(a.out, "\nrun saved: %s\n  file: %s\n  failcraft export %s\n", id, filepath.Join(home, "runs", id, "run.json.gz"), id)
}

// failedChecks returns the ids of the checks whose status is "fail", or an error when the checks cannot be read.
func failedChecks(s engine.RunSummary) ([]string, error) {
	var sum struct {
		Checks []struct{ ID, Status string } `json:"checks"`
	}
	if err := json.Unmarshal(s.SimSummary, &sum); err != nil {
		return nil, fmt.Errorf("cannot read the checks of this run, so --fail-on-check cannot pass it: %w", err)
	}
	var failed []string
	for _, c := range sum.Checks {
		if c.Status == "fail" {
			failed = append(failed, c.ID)
		}
	}
	return failed, nil
}

// printChecks prints the checks table of a real run: status, value, the estimate label and the first witness.
func printChecks(a *app, s engine.RunSummary) {
	var sum struct {
		Checks []struct {
			ID        string     `json:"id"`
			Status    string     `json:"status"`
			Value     float64    `json:"value"`
			Witnesses [][]uint64 `json:"witnesses"`
			Estimate  bool       `json:"estimate"`
		} `json:"checks"`
		WitnessEvents []struct {
			ID    uint64 `json:"id"`
			TNs   uint64 `json:"t_ns"`
			Box   string `json:"box"`
			Buyer uint32 `json:"buyer"`
			Kind  struct {
				Type string `json:"type"`
			} `json:"kind"`
		} `json:"witness_events"`
	}
	if err := json.Unmarshal(s.SimSummary, &sum); err != nil {
		_, _ = fmt.Fprintln(a.errOut, "cannot read the checks:", err)
		return
	}
	_, _ = fmt.Fprintf(a.out, "%-20s %-6s %10s\n", "CHECK", "STATUS", "VALUE")
	for _, c := range sum.Checks {
		label := ""
		if c.Estimate {
			label = "  (estimate)"
		}
		_, _ = fmt.Fprintf(a.out, "%-20s %-6s %10g%s\n", c.ID, c.Status, c.Value, label)
		if len(c.Witnesses) == 0 {
			continue
		}
		var parts []string
		for _, id := range c.Witnesses[0] {
			for _, e := range sum.WitnessEvents {
				if e.ID == id {
					parts = append(parts, fmt.Sprintf("%s by buyer %d at %.3fs", e.Kind.Type, e.Buyer, float64(e.TNs)/1e9))
				}
			}
		}
		_, _ = fmt.Fprintf(a.out, "  witness: %s\n", strings.Join(parts, "; "))
	}
}

// mysqlDeps is stackDeps for a design whose stock store is MySQL.
func (a *app) mysqlDeps(ctx context.Context, d flashsale.Design, st stack.State, own *flashsale.OwnPostgres, ownMy *flashsale.OwnMySQL, ep realrun.Endpoints,
	eps map[string]map[int]string, fx *faults.Executor, store flashsale.Box, sim string) (realrun.Deps, stack.State, func(), error) {
	var deps realrun.Deps
	var client *flashsale.MySQLClient
	var err error
	if ownMy != nil {
		if client, err = flashsale.OpenMySQL(ctx, ownMy.ClientDSN()); err == nil {
			client.CountUser(ownMy.User)
		}
	} else {
		hp, ok := eps[store.ID][flashsale.StorePort(store)]
		if !ok {
			return deps, st, nil, fmt.Errorf("%s %q has no published port: is the stack up? run `failcraft up %s`", store.Kind, store.ID, sim)
		}
		client, err = flashsale.OpenMySQL(ctx, flashsale.StoreRootDSN(store, hp, st.Secrets))
	}
	if err != nil {
		return deps, st, nil, err
	}
	eng, err := a.eng(ctx)
	var env engine.Environment
	if err == nil {
		var svcs []stack.Service
		if svcs, err = renderServices(d, st, own, ownMy); err == nil {
			env, err = realrun.CaptureEnvironment(ctx, a.docker, svcs, version, "")
		}
	}
	if err != nil {
		_ = client.Close()
		return deps, st, nil, err
	}
	var poolGauges func(context.Context) (map[string]float64, error)
	for _, b := range d.Boxes {
		if b.Kind == "connection_pooler" && flashsale.TechOf(b) == "proxysql" {
			hp, ok := eps[b.ID][flashsale.ProxySQLAdminPort]
			if !ok {
				_ = client.Close()
				return deps, st, nil, fmt.Errorf("proxysql %q has no published admin port: is the stack up? run `failcraft up %s`", b.ID, sim)
			}
			pw := st.Secrets.MySQLApp
			if ownMy != nil && store.Kind == "mysql" {
				pw = ownMy.Password
			}
			poolGauges = flashsale.NewProxySQLPoller(b.ID, hp, pw).Gauges
		}
	}
	deps = realrun.Deps{Engine: eng, PoolGauges: poolGauges, MySQL: client, Endpoints: ep, Design: d, Env: env, HTTP: &http.Client{Timeout: 10 * time.Second}, Faults: fx}
	return deps, st, func() { _ = client.Close() }, nil
}

// countOrders counts the orders on whichever node answers as primary at dsn, on a fresh connection: a failover
// leaves the long-lived ones pointing at a dead node.
func countOrders(ctx context.Context, dsn string) (int64, error) {
	ctx, cancel := context.WithTimeout(ctx, 3*time.Second)
	defer cancel()
	c, err := pgx.Connect(ctx, dsn)
	if err != nil {
		return 0, err
	}
	defer func() { _ = c.Close(context.WithoutCancel(ctx)) }()
	var n int64
	err = c.QueryRow(ctx, "SELECT CASE WHEN pg_is_in_recovery() THEN -1 ELSE (SELECT count(*) FROM orders) END").Scan(&n)
	if err == nil && n < 0 {
		err = errors.New("the node answering is not a primary")
	}
	return n, err
}
