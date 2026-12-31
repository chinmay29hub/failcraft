package main

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"maps"
	"net"
	"os"
	"os/signal"
	"path/filepath"
	"reflect"
	"slices"
	"strconv"
	"strings"
	"syscall"
	"time"

	"github.com/spf13/cobra"

	"github.com/chinmay29hub/failcraft/cli/internal/assets"
	"github.com/chinmay29hub/failcraft/cli/internal/docker"
	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
	"github.com/chinmay29hub/failcraft/cli/internal/images"
	"github.com/chinmay29hub/failcraft/cli/internal/preflight"
	realrun "github.com/chinmay29hub/failcraft/cli/internal/run"
	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

const (
	postgresPort = 5432
)

// confirm asks prompt unless yes is set. Without a terminal it refuses rather than guess.
func (a *app) confirm(prompt string, yes bool) error {
	if yes {
		return nil
	}
	if !a.interactive {
		return exitError{code: 2, err: errors.New("pass --yes to confirm non-interactively")}
	}
	ok, err := preflight.Confirm(a.in, a.out, prompt)
	if err != nil {
		return err
	}
	if !ok {
		return errors.New("cancelled")
	}
	return nil
}

// realDesign resolves a design for a sim and refuses one that cannot run for real, naming every reason.
// The sim check comes first: until P2b, the engine would reject an unknown box kind with a schema error.
func realDesign(sim, design, target string) (id string, raw json.RawMessage, d flashsale.Design, err error) {
	if sim != flashsale.SimID {
		return "", nil, d, fmt.Errorf("unknown sim %q: only %q runs for real", sim, flashsale.SimID)
	}
	simFS, err := assets.Sim(sim)
	if err != nil {
		return "", nil, d, err
	}
	id, raw, err = flashsale.ResolveDesign(simFS, design)
	if err != nil {
		return "", nil, d, err
	}
	if d, err = flashsale.ParseDesign(raw); err != nil {
		return "", nil, d, err
	}
	if msgs := d.UnsupportedFor(target); len(msgs) > 0 {
		return "", nil, d, fmt.Errorf("this design cannot run for real:\n  %s", strings.Join(msgs, "\n  "))
	}
	return id, raw, d, nil
}

// defaultRequest is the run request of the default scenario on a design: what `up` validates and what the
// web UI starts from.
func defaultRequest(sim string, design json.RawMessage) ([]byte, error) {
	simFS, err := assets.Sim(sim)
	if err != nil {
		return nil, err
	}
	d, err := flashsale.ParseDesign(design)
	if err != nil {
		return nil, err
	}
	scenario, err := defaultRunScenario(simFS, d)
	if err != nil {
		return nil, err
	}
	return realrun.BuildRequest(design, scenario, "000000000000002a", 10000)
}

// validateDesign has the engine check the design with the default scenario, so a design the model would
// reject never starts a container. The engine's message is returned as it is.
func (a *app) validateDesign(ctx context.Context, sim string, design json.RawMessage) error {
	req, err := defaultRequest(sim, design)
	if err != nil {
		return err
	}
	e, err := a.eng(ctx)
	if err != nil {
		return err
	}
	return e.Validate(ctx, req)
}

func newUpCmd(a *app) *cobra.Command {
	var design, target, ownDSN, ownMySQLDSN, profile string
	var yes, noUI, observability, emulateAMD64 bool
	var optIn []string
	var uf uiFlags
	cmd := &cobra.Command{
		Use:   "up <sim>",
		Short: "Start a design's containers on this machine",
		Args:  cobra.ExactArgs(1),
		RunE: func(cmd *cobra.Command, args []string) error {
			sim := args[0]
			if err := uf.validate(); err != nil {
				return err
			}
			for _, name := range []string{"postgres", "mysql"} {
				if cmd.Flags().Changed(name) && cmd.Flag(name).Value.String() == "" {
					return exitError{code: 2, err: fmt.Errorf("--%s needs a connection string (use no flag to run a container instead)", name)}
				}
			}
			switch target {
			case "docker":
			case "k8s":
				if ownDSN != "" {
					return exitError{code: 2, err: errors.New("--postgres works only with --target docker")}
				}
				if ownMySQLDSN != "" {
					return exitError{code: 2, err: errors.New("--mysql works only with --target docker")}
				}
				if observability { // fc-lgtm runs as root; the k8s target's pods run as non-root, and that is unverified
					return exitError{code: 2, err: errors.New("--observability is not available with --target k8s yet: the Grafana LGTM image needs root, and the k8s target runs every pod as non-root")}
				}
				if emulateAMD64 {
					return exitError{code: 2, err: errors.New("--emulate-amd64 works only with --target docker")}
				}
				if len(optIn) > 0 { // the k8s target installs its images from charts; it has no opt-in list
					return exitError{code: 2, err: errors.New("--opt-in works only with --target docker")}
				}
				// Helm marks an interrupted install failed (not pending) only when its context is cancelled.
				ctx, stop := signal.NotifyContext(cmd.Context(), os.Interrupt, syscall.SIGTERM)
				defer stop()
				return a.upKube(ctx, sim, upFlags{design: design, profile: profile, yes: yes, noUI: noUI, observability: observability, ui: uf})
			default:
				return exitError{code: 2, err: fmt.Errorf("unknown target %q: use docker or k8s", target)}
			}
			id, raw, d, err := realDesign(sim, design, target)
			if err != nil {
				return err
			}
			if err := a.validateDesign(cmd.Context(), sim, raw); err != nil {
				return err
			}
			if ownDSN != "" && ownMySQLDSN != "" {
				return exitError{code: 2, err: errors.New("--postgres and --mysql cannot be combined")}
			}
			var ownMy *flashsale.OwnMySQL
			if ownMySQLDSN != "" {
				if len(d.IDsOfKind("mysql")) == 0 {
					return exitError{code: 2, err: errors.New("--mysql needs a design whose stock store is a mysql box")}
				}
				o, err := flashsale.ParseOwnMySQL(cmd.Context(), ownMySQLDSN, a.lookup)
				if err != nil {
					return ownExit(err)
				}
				mf, err := a.inspectOwnMySQL(cmd.Context(), o)
				if err != nil {
					return ownExit(err)
				}
				if err := mf.Refusal(); err != nil {
					return ownExit(err)
				}
				_, _ = fmt.Fprintf(a.out, "own mysql  %s (MySQL %s)\n  creates     database %s; nothing else is touched\n  saved       the connection string, in stack.json (mode 0600)\n",
					o.Display(), mf.ServerVersion, flashsale.MySQLDatabase)
				ownMy = &o
			}
			var own *flashsale.OwnPostgres
			var facts flashsale.OwnFacts
			if ownDSN != "" {
				if len(d.IDsOfKind("postgres")) == 0 {
					return exitError{code: 2, err: errors.New("--postgres needs a design whose stock store is a postgres box")}
				}
				o, err := flashsale.ParseOwnPostgres(cmd.Context(), ownDSN, a.lookup)
				if err != nil {
					return ownExit(err)
				}
				if facts, err = a.inspectOwn(cmd.Context(), o); err != nil {
					return ownExit(err)
				}
				if err := facts.Refusal(); err != nil {
					return ownExit(err)
				}
				own = &o
			}
			home, err := stack.Home()
			if err != nil {
				return err
			}
			project, err := stack.ProjectName(sim)
			if err != nil {
				return err
			}
			// Reuse the passwords so a stack that is already up (or whose data volume survived `down`) keeps working.
			prev, err := stack.LoadState(home, sim)
			secrets := prev.Secrets
			switch {
			case errors.Is(err, stack.ErrNoStack):
				if secrets, err = stack.NewSecrets(); err != nil {
					return err
				}
			case err != nil:
				return err
			case prev.Target == "k8s" || prev.OwnPostgres != ownDSN || prev.OwnMySQL != ownMySQLDSN: // D6: one target at a time
				return fmt.Errorf("a stack is already up (%s): run failcraft down --purge first", a.targetName(cmd.Context(), prev))
			case (prev.DesignID != id || !sameJSON(prev.Design, raw)) && a.stackHasContainers(cmd.Context(), home, sim, prev):
				// Compose recreates only part of a running stack when the design changes, and the new one can fail to start.
				// Every design file has the id "custom", so the content is compared too.
				return fmt.Errorf("design %s is still up: run failcraft down first (your data is kept), then failcraft up %s --design %s", prev.DesignID, sim, design)
			}
			imgs, err := images.Load()
			if err != nil {
				return err
			}
			for _, name := range optIn {
				if _, ok := imgs[name]; !ok {
					return exitError{code: 2, err: fmt.Errorf("unknown --opt-in %q: use one of %s", name, strings.Join(slices.Sorted(maps.Keys(imgs)), ", "))}
				}
			}
			svcs, err := flashsale.Services(d, flashsale.RenderOptions{Images: imgs, Secrets: secrets, Observability: observability, Own: own, OwnMySQL: ownMy})
			if err != nil {
				return err
			}
			if err := a.runPreflight(cmd.Context(), project, svcs, imgs, optIn, emulateAMD64); err != nil {
				return err
			}
			prompt := fmt.Sprintf("Start %d containers for %s design %s? [y/N] ", len(svcs), sim, id)
			if own != nil {
				printOwnPlan(a, d, *own, facts, filepath.Join(stack.Dir(home, sim), "stack.json"))
				prompt = fmt.Sprintf("Create schema %s in %s on %s and start %d containers? [y/N] ",
					flashsale.OwnSchema, own.Database, ownHostPort(*own), len(svcs))
			}
			if err := a.confirm(prompt, yes); err != nil {
				return err
			}
			compose, err := stack.RenderCompose(project, svcs)
			if err != nil {
				return err
			}
			if err := stack.WriteCompose(home, sim, compose); err != nil {
				return err
			}
			if err := stack.SaveState(home, stack.State{Sim: sim, DesignID: id, Project: project, Design: raw,
				Secrets: secrets, Observability: observability, OwnPostgres: ownDSN, OwnMySQL: ownMySQLDSN, CreatedAt: time.Now().UTC()}); err != nil {
				return err
			}
			// Ctrl-C while the containers come up must not leave half a stack running.
			upCtx, stop := signal.NotifyContext(cmd.Context(), os.Interrupt, syscall.SIGTERM)
			defer stop()
			cmd.SetContext(upCtx)
			dc := a.docker.In(stack.Dir(home, sim))
			file := stack.ComposePath(home, sim)
			start := func() error {
				if own != nil {
					if err := a.upOwn(cmd.Context(), *own, dc, project, file); err != nil {
						return err
					}
					return nil
				}
				if ownMy != nil {
					if err := a.migrateOwnMySQL(cmd.Context(), *ownMy); err != nil {
						return ownExit(err)
					}
					if err := dc.ComposeUp(cmd.Context(), project, file, a.errOut); err != nil {
						return fmt.Errorf("%w\nif a checkout container is unhealthy, it could not reach %s; MySQL must accept connections from the Docker bridge",
							err, net.JoinHostPort(ownMy.ContainerHost(), strconv.Itoa(int(ownMy.Port))))
					}
					return nil
				}
				// The store first: the checkout replicas only turn healthy once failcraft_app exists, and migrating creates it.
				store, ok := d.Box(flashsale.StoreBoxID(d))
				if !ok {
					return errors.New("the design has no SQL stock store")
				}
				port := flashsale.StorePort(store)
				if err := dc.ComposeUp(cmd.Context(), project, file, a.errOut, store.ID); err != nil {
					return err
				}
				cs, err := dc.ComposePs(cmd.Context(), project)
				if err != nil {
					return err
				}
				hostport, ok := stack.Endpoints(cs)[store.ID][port]
				if !ok {
					return fmt.Errorf("%s %q has no published port: is it running? (docker compose -p %s ps)", store.Kind, store.ID, project)
				}
				tech := flashsale.TechOf(store)
				switch {
				case flashsale.IsMySQLWire(store):
					err = a.migrateMySQL(cmd.Context(), tech, flashsale.StoreRootDSN(store, hostport, secrets), secrets.MySQLApp)
					if flashsale.IsMySQLAuthError(err) {
						err = fmt.Errorf("%w\nthe data volume predates this state: run `failcraft down --purge`", err)
					}
				case store.Kind == "distributed_sql":
					err = a.migrateDist(cmd.Context(), tech, flashsale.StoreAdminDSN(store, hostport, secrets), secrets.PGApp)
				default:
					if err = a.migrate(cmd.Context(), flashsale.SuperDSN(hostport, secrets.PGSuper), secrets.PGApp); flashsale.IsAuthError(err) {
						err = fmt.Errorf("%w\nthe data volume predates this state: run `failcraft down --purge`", err)
					}
				}
				if err != nil {
					return err
				}
				if err := dc.ComposeUp(cmd.Context(), project, file, a.errOut); err != nil {
					return err
				}
				return nil
			}
			if err := start(); err != nil {
				if upCtx.Err() != nil {
					a.abortUp(dc, project)
				}
				return err
			}
			return a.finishUp(cmd, dc, sim, id, project, observability, noUI, uf)
		},
	}
	cmd.Flags().StringVar(&design, "design", "1", "preset number or id, or the path of a design file")
	cmd.Flags().BoolVar(&yes, "yes", false, "do not ask for confirmation")
	cmd.Flags().BoolVar(&noUI, "no-ui", false, "do not serve the web UI after the stack is up")
	uf.register(cmd)
	cmd.Flags().BoolVar(&observability, "observability", false, "also start the Grafana LGTM stack")
	cmd.Flags().StringVar(&target, "target", "docker", "where to run: docker, or k8s (failcraft's own local kind cluster)")
	cmd.Flags().StringVar(&profile, "profile", "lean", "k8s cluster size: lean (1 node) or full (3 nodes)")
	cmd.Flags().StringVar(&ownMySQLDSN, "mysql", "", "use your own local MySQL 8 (loopback or private address, go-sql-driver DSN) instead of a container; Failcraft works only in database failcraft_flashsale")
	cmd.Flags().StringVar(&ownDSN, "postgres", "", "use your own local Postgres (loopback or private address) instead of a container; Failcraft works only in schema failcraft_flashsale")
	cmd.Flags().StringSliceVar(&optIn, "opt-in", nil, "opt in to non-OSI or resource-heavy images (comma-separated)")
	cmd.Flags().BoolVar(&emulateAMD64, "emulate-amd64", false, "run amd64-only images under x86 emulation on arm64 (slow)")
	return cmd
}

// abortUp is the Ctrl-C path of `up`: it stops what the interrupted Compose call started (data volumes stay) and
// names the one command that finishes the job if even that fails.
func (a *app) abortUp(dc docker.Client, project string) {
	ctx, cancel := context.WithTimeout(context.Background(), 2*time.Minute)
	defer cancel()
	if err := dc.ComposeDown(ctx, project, false); err != nil {
		_, _ = fmt.Fprintf(a.errOut, "interrupted; could not stop the partial stack (%v): run `failcraft down` (add --purge to delete its data)\n", err)
		return
	}
	_, _ = fmt.Fprintln(a.errOut, "interrupted: the partial stack was stopped; its data was kept (`failcraft down --purge` deletes it)")
}

// runPreflight gathers Docker facts, evaluates preflight rules, prints the report, and applies emulation if requested.
func (a *app) runPreflight(ctx context.Context, project string, svcs []stack.Service, imgs images.Table, optIn []string, emulateAMD64 bool) error {
	f := preflight.Gather(ctx, a.docker, svcs, project, 0)
	f.OptIn = optIn
	f.EmulateAMD64 = emulateAMD64
	report := preflight.Evaluate(f, svcs, imgs)
	report.Print(a.out)
	if report.Refused() {
		return exitError{code: 2, err: errors.New("pre-flight found problems that block this run")}
	}
	if emulateAMD64 {
		preflight.ApplyEmulation(svcs, imgs, docker.Platform(f.Info))
	}
	return nil
}

// finishUp prints where the running stack's ports are, then serves the web UI unless noUI.
func (a *app) finishUp(cmd *cobra.Command, dc docker.Client, sim, id, project string, observability, noUI bool, uf uiFlags) error {
	cs, err := dc.ComposePs(cmd.Context(), project)
	if err != nil {
		return err
	}
	eps := stack.Endpoints(cs)
	printEndpoints(a, sim, id, project, eps)
	if g, ok := eps[flashsale.LGTMService][flashsale.LGTMGrafanaPort]; ok && observability {
		_, _ = fmt.Fprintf(a.out, "grafana  http://%s\n", g)
	}
	if noUI {
		return nil
	}
	return a.serveUI(cmd.Context(), sim, uf)
}

// upOwn migrates the own instance's schema, then starts every service at once: there is no postgres container.
// A failed start keeps the state (so `down` can clean up) and names the usual cause.
func (a *app) upOwn(ctx context.Context, o flashsale.OwnPostgres, dc docker.Client, project, file string) error {
	if err := a.migrateOwn(ctx, o); err != nil {
		return ownExit(err)
	}
	if err := dc.ComposeUp(ctx, project, file, a.errOut); err != nil {
		return fmt.Errorf("%w\nif a checkout container is unhealthy, it could not reach %s; on Linux, Postgres must listen on the Docker bridge (listen_addresses) and pg_hba.conf must allow 172.16.0.0/12",
			err, net.JoinHostPort(o.ContainerHost(), strconv.Itoa(int(o.Port))))
	}
	return nil
}

// ownExit maps an own-instance policy refusal to exit 2; other errors keep exit 1.
func ownExit(err error) error {
	if errors.Is(err, flashsale.ErrOwnRefused) {
		return exitError{code: 2, err: err}
	}
	return err
}

// ownHostPort is the own instance's host:port as typed.
func ownHostPort(o flashsale.OwnPostgres) string {
	return net.JoinHostPort(o.Host, strconv.Itoa(int(o.Port)))
}

// stackHasContainers reports whether the sim's Compose project has any container, running or not.
func (a *app) stackHasContainers(ctx context.Context, home, sim string, st stack.State) bool {
	cs, err := a.docker.In(stack.Dir(home, sim)).ComposePs(ctx, st.Project)
	return err == nil && len(cs) > 0
}

// sameJSON reports whether two JSON documents hold the same value, whatever their formatting.
func sameJSON(x, y []byte) bool {
	var a, b any
	return json.Unmarshal(x, &a) == nil && json.Unmarshal(y, &b) == nil && reflect.DeepEqual(a, b)
}

// targetName names a saved stack's target without its password.

func (a *app) targetName(ctx context.Context, st stack.State) string {
	if st.Target == "k8s" {
		return "kind cluster " + st.Project
	}
	if o, err := flashsale.ParseOwnMySQL(ctx, st.OwnMySQL, a.lookup); st.OwnMySQL != "" {
		if err == nil {
			return o.Display()
		}
		return "your own mysql"
	}
	dsn := st.OwnPostgres
	if dsn == "" {
		return "docker postgres"
	}
	if o, err := flashsale.ParseOwnPostgres(ctx, dsn, a.lookup); err == nil {
		return o.Display()
	}
	return "your own postgres"
}

// printOwnPlan says what up will do on an own instance, and what of the design does not apply to it (D4).
func printOwnPlan(a *app, d flashsale.Design, o flashsale.OwnPostgres, f flashsale.OwnFacts, statePath string) {
	var maxConns, pools int
	var cores float64
	for _, b := range d.Boxes {
		var c struct {
			MaxConnections int     `json:"max_connections"`
			CPUCores       float64 `json:"cpu_cores"`
			PoolSize       int     `json:"pool_size"`
			Replicas       int     `json:"replicas"`
		}
		_ = json.Unmarshal(b.Raw, &c) // the engine has validated the design
		switch b.Kind {
		case "postgres":
			maxConns, cores = c.MaxConnections, c.CPUCores
		case "checkout":
			pools += c.PoolSize * c.Replicas
		}
	}
	w := a.out
	_, _ = fmt.Fprintf(w, "own postgres  %s (PostgreSQL %s)\n", o.Display(), f.ServerVersion)
	_, _ = fmt.Fprintf(w, "  creates     schema %s (tables skus, orders, idempotency_keys); nothing else is touched\n", flashsale.OwnSchema)
	_, _ = fmt.Fprintf(w, "  saved       the connection string, in %s (mode 0600)\n", statePath)
	_, _ = fmt.Fprintf(w, "  note        the design's max_connections (%d) and cpu_cores (%g) are not applied to your server (max_connections %d, %d in use)\n",
		maxConns, cores, f.MaxConnections, f.Connections)
	// +2: the CLI's own sessions next to the checkout pools.
	if free := f.MaxConnections - f.Connections; pools+2 > free {
		_, _ = fmt.Fprintf(w, "  warning     the checkout pools and Failcraft need up to %d connections, but your server has %d free\n", pools+2, free)
	}
}

// printEndpoints lists where each published port lives. Passwords stay in the state file.
func printEndpoints(a *app, sim, id, project string, eps map[string]map[int]string) {
	_, _ = fmt.Fprintf(a.out, "%s design %s is up (project %s)\n", sim, id, project)
	for _, svc := range slices.Sorted(maps.Keys(eps)) {
		for _, port := range slices.Sorted(maps.Keys(eps[svc])) {
			_, _ = fmt.Fprintf(a.out, "  %-20s %5d -> %s\n", svc, port, eps[svc][port])
		}
	}
}
