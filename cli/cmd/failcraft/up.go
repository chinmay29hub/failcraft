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

const postgresPort = 5432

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
	var design, target, ownDSN, profile string
	var yes, noUI, observability, emulateAMD64 bool
	var optIn []string
	var uf uiFlags
	cmd := &cobra.Command{
		Use:   "up <sim>",
		Short: "Start a design's containers on this machine",
		Args:  cobra.ExactArgs(1),
		RunE: func(cmd *cobra.Command, args []string) error {
			sim := args[0]
			switch target {
			case "docker":
			case "k8s":
				if ownDSN != "" {
					return exitError{code: 2, err: errors.New("--postgres works only with --target docker")}
				}
				if observability { // fc-lgtm runs as root; the k8s target's pods run as non-root, and that is unverified
					return exitError{code: 2, err: errors.New("--observability is not available with --target k8s yet: the Grafana LGTM image needs root, and the k8s target runs every pod as non-root")}
				}
				if emulateAMD64 {
					return exitError{code: 2, err: errors.New("--emulate-amd64 works only with --target docker")}
				}
				// Helm marks an interrupted install failed (not pending) only when its context is cancelled.
				ctx, stop := signal.NotifyContext(cmd.Context(), os.Interrupt, syscall.SIGTERM)
				defer stop()
				return a.upKube(ctx, sim, upFlags{design: design, profile: profile, yes: yes, noUI: noUI, observability: observability, ui: uf})
			default:
				return fmt.Errorf("unknown target %q: use docker or k8s", target)
			}
			id, raw, d, err := realDesign(sim, design, target)
			if err != nil {
				return err
			}
			if err := a.validateDesign(cmd.Context(), sim, raw); err != nil {
				return err
			}
			var own *flashsale.OwnPostgres
			var facts flashsale.OwnFacts
			if ownDSN != "" {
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
			case prev.Target == "k8s" || prev.OwnPostgres != ownDSN: // D6: one target at a time
				return fmt.Errorf("a stack is already up (%s): run failcraft down --purge first", a.targetName(cmd.Context(), prev))
			}
			imgs, err := images.Load()
			if err != nil {
				return err
			}
			svcs, err := flashsale.Services(d, flashsale.RenderOptions{Images: imgs, Secrets: secrets, Observability: observability, Own: own})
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
				Secrets: secrets, Observability: observability, OwnPostgres: ownDSN, CreatedAt: time.Now().UTC()}); err != nil {
				return err
			}
			file := stack.ComposePath(home, sim)
			dc := a.docker.In(stack.Dir(home, sim))
			if own != nil {
				if err := a.upOwn(cmd.Context(), *own, dc, project, file); err != nil {
					return err
				}
				return a.finishUp(cmd, dc, sim, id, project, observability, noUI, uf)
			}
			// Postgres first: the checkout replicas only turn healthy once failcraft_app exists, and Migrate creates it.
			pg := d.IDsOfKind("postgres")[0] // Unsupported() guarantees exactly one
			if err := dc.ComposeUp(cmd.Context(), project, file, a.errOut, pg); err != nil {
				return err
			}
			cs, err := dc.ComposePs(cmd.Context(), project)
			if err != nil {
				return err
			}
			hostport, ok := stack.Endpoints(cs)[pg][postgresPort]
			if !ok {
				return fmt.Errorf("postgres %q has no published port: is it running? (docker compose -p %s ps)", pg, project)
			}
			if err := a.migrate(cmd.Context(), flashsale.SuperDSN(hostport, secrets.PGSuper), secrets.PGApp); err != nil {
				if flashsale.IsAuthError(err) {
					return fmt.Errorf("%w\nthe data volume predates this state: run `failcraft down --purge`", err)
				}
				return err
			}
			if err := dc.ComposeUp(cmd.Context(), project, file, a.errOut); err != nil {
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
	cmd.Flags().StringVar(&ownDSN, "postgres", "", "use your own local Postgres (loopback or private address) instead of a container; Failcraft works only in schema failcraft_flashsale")
	cmd.Flags().StringSliceVar(&optIn, "opt-in", nil, "opt in to non-OSI or resource-heavy images (comma-separated)")
	cmd.Flags().BoolVar(&emulateAMD64, "emulate-amd64", false, "run amd64-only images under x86 emulation on arm64 (slow)")
	return cmd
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

// targetName names a saved stack's target without its password.
func (a *app) targetName(ctx context.Context, st stack.State) string {
	if st.Target == "k8s" {
		return "kind cluster " + st.Project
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
