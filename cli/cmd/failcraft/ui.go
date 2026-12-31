package main

import (
	"context"
	"errors"
	"fmt"
	"io/fs"
	"net"
	"net/http"
	"net/url"
	"os"
	"os/signal"
	"sync"
	"syscall"
	"time"

	"github.com/spf13/cobra"

	"github.com/chinmay29hub/failcraft/cli/internal/assets"
	"github.com/chinmay29hub/failcraft/cli/internal/docker"
	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
	"github.com/chinmay29hub/failcraft/cli/internal/images"
	realrun "github.com/chinmay29hub/failcraft/cli/internal/run"
	"github.com/chinmay29hub/failcraft/cli/internal/server"
	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

// uiFlags are the web UI flags of `up` and `ui`.
type uiFlags struct {
	noOpen bool
	port   int
	devUI  string
}

func (f *uiFlags) register(cmd *cobra.Command) {
	cmd.Flags().BoolVar(&f.noOpen, "no-open", false, "do not open a browser")
	cmd.Flags().IntVar(&f.port, "ui-port", 0, "port of the web UI on 127.0.0.1 (default: a free one)")
	cmd.Flags().StringVar(&f.devUI, "dev-ui", "", "serve the UI from a local dev server, e.g. http://127.0.0.1:3000")
}

func (f uiFlags) validate() error {
	if f.port < 0 || f.port > 65535 {
		return exitError{code: 2, err: fmt.Errorf("invalid --ui-port %d: use 0 (a free port) or 1..65535", f.port)}
	}
	if f.devUI != "" { // checked here so a bad URL fails before `up` starts any container
		u, err := url.Parse(f.devUI)
		if err != nil {
			return exitError{code: 2, err: fmt.Errorf("invalid --dev-ui: %w", err)}
		}
		if err := server.CheckDevUI(u); err != nil {
			return exitError{code: 2, err: err}
		}
	}
	return nil
}

// source is where the UI comes from: the embedded export, or the --dev-ui server.
func (f uiFlags) source() (fs.FS, *url.URL, error) {
	if f.devUI == "" {
		web, err := assets.Web()
		return web, nil, err
	}
	u, err := url.Parse(f.devUI)
	return nil, u, err
}

func newUICmd(a *app) *cobra.Command {
	var f uiFlags
	cmd := &cobra.Command{
		Use:   "ui [sim]",
		Short: "Serve the web UI for the stack that is up",
		Args:  cobra.MaximumNArgs(1),
		RunE: func(cmd *cobra.Command, args []string) error {
			sim := flashsale.SimID
			if len(args) == 1 {
				sim = args[0]
			}
			if sim != flashsale.SimID {
				return fmt.Errorf("unknown sim %q: only %q runs for real", sim, flashsale.SimID)
			}
			if err := f.validate(); err != nil {
				return err
			}
			home, err := stack.Home()
			if err != nil {
				return err
			}
			if _, err := stack.LoadState(home, sim); errors.Is(err, stack.ErrNoStack) {
				return fmt.Errorf("no stack is up: run `failcraft up %s`", sim)
			} else if err != nil {
				return err
			}
			return a.serveUI(cmd.Context(), sim, f)
		},
	}
	f.register(cmd)
	return cmd
}

// serveUI serves the web UI until SIGINT or SIGTERM. A run in progress is cancelled, and has reverted its
// faults, before it returns.
func (a *app) serveUI(ctx context.Context, sim string, f uiFlags) error {
	static, dev, err := f.source()
	if err != nil {
		return err
	}
	ctx, stop := signal.NotifyContext(ctx, os.Interrupt, syscall.SIGTERM)
	defer stop()
	home, err := stack.Home()
	if err != nil {
		return err
	}
	token, err := server.NewSecret()
	if err != nil {
		return err
	}
	csrf, err := server.NewSecret()
	if err != nil {
		return err
	}
	e, err := a.eng(ctx)
	if err != nil {
		return err
	}
	info, err := e.Info(ctx)
	if err != nil {
		return err
	}
	ln, port, err := server.Listen(f.port)
	if err != nil {
		return err
	}
	// runMu is held for the whole of a run, so stopping can wait for it; once closed, no run starts.
	var runMu sync.Mutex
	closed := false
	h, err := server.New(server.Options{
		Port: port, Token: token, CSRF: csrf, Static: static, DevUI: dev, CLIVersion: version, Engine: info,
		Stack: func(ctx context.Context) (*server.StackView, error) { return a.stackView(ctx, sim) },
		Run: func(rctx context.Context, request []byte, pub realrun.Publisher) error {
			runMu.Lock()
			defer runMu.Unlock()
			if closed {
				return errors.New("failcraft is stopping the UI")
			}
			rctx, cancel := context.WithCancel(rctx)
			defer cancel()
			defer context.AfterFunc(ctx, cancel)()
			err := a.runFromUI(rctx, sim, request, pub)
			if err != nil {
				_, _ = fmt.Fprintln(a.errOut, "run:", err)
			}
			return err
		},
		Runs:    func() ([]realrun.Meta, error) { return realrun.List(home) },
		OpenRun: func(id string) ([]byte, error) { return realrun.Open(home, id) },
	})
	if err != nil {
		_ = ln.Close()
		return err
	}
	srv := &http.Server{Handler: h, ReadHeaderTimeout: 10 * time.Second, WriteTimeout: time.Minute, IdleTimeout: 2 * time.Minute,
		BaseContext: func(net.Listener) context.Context { return ctx }} // event streams end when the UI stops
	served := make(chan error, 1)
	go func() { served <- srv.Serve(ln) }()
	u := fmt.Sprintf("http://127.0.0.1:%d/lab/real/?token=%s", port, token)
	_, _ = fmt.Fprintf(a.out, "web UI: %s\n(Ctrl-C stops the UI)\n", u)
	if !f.noOpen {
		openBrowser(ctx, a.errOut, u)
	}
	var serveErr error
	select {
	case <-ctx.Done():
	case serveErr = <-served:
	}
	stop() // cancels the active run; a second Ctrl-C now quits at once
	sctx, cancel := context.WithTimeout(context.WithoutCancel(ctx), 5*time.Second)
	defer cancel()
	_ = srv.Shutdown(sctx)
	runMu.Lock()
	closed = true
	runMu.Unlock()
	if serveErr != nil {
		return serveErr
	}
	_, _ = fmt.Fprintln(a.out, "stack is still running; `failcraft down` stops it")
	return nil
}

// runFromUI is one run started from the web UI: fresh connections to the stack, the run, and its saved file.
func (a *app) runFromUI(ctx context.Context, sim string, request []byte, pub realrun.Publisher) error {
	home, err := stack.Home()
	if err != nil {
		return err
	}
	simFS, err := assets.Sim(sim)
	if err != nil {
		return err
	}
	profile, err := loadPredictionProfile(simFS, home, "auto")
	if err != nil {
		return err
	}
	deps, st, closeDB, err := a.deps(ctx, sim)
	if err != nil {
		return err
	}
	defer closeDB()
	rf, ledger, err := realrun.Execute(ctx, deps, realrun.Options{
		Request: request,
		Profile: &profile,
		Warn:    func(warning string) { _, _ = fmt.Fprintln(a.errOut, "warning:", warning) },
	}, pub)
	if err != nil {
		return err
	}
	_, err = realrun.Save(home, rf, ledger, st.DesignID)
	return err
}

// stackView describes the stack that is up, for the web UI: every rendered service with its Compose (or
// Kubernetes workload) state, and the default run request on its design. It is nil when no stack is up.
func (a *app) stackView(ctx context.Context, sim string) (*server.StackView, error) {
	home, err := stack.Home()
	if err != nil {
		return nil, err
	}
	st, err := stack.LoadState(home, sim)
	if errors.Is(err, stack.ErrNoStack) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	d, err := flashsale.ParseDesign(st.Design)
	if err != nil {
		return nil, err
	}
	req, err := defaultRequest(sim, st.Design)
	if err != nil {
		return nil, err
	}
	if st.Target == "k8s" {
		svcs, err := kubeServices(d, st)
		if err != nil {
			return nil, err
		}
		views, err := a.kubeServiceViews(ctx, home, st, svcs)
		if err != nil {
			return nil, err
		}
		return &server.StackView{Sim: st.Sim, DesignID: st.DesignID, Project: st.Project, Services: views, DefaultRequest: req}, nil
	}
	imgs, err := images.Load()
	if err != nil {
		return nil, err
	}
	svcs, err := flashsale.Services(d, flashsale.RenderOptions{Images: imgs, Secrets: st.Secrets, Observability: st.Observability})
	if err != nil {
		return nil, err
	}
	cs, err := a.docker.In(stack.Dir(home, sim)).ComposePs(ctx, st.Project)
	if err != nil {
		return nil, err
	}
	ps := map[string]docker.Container{}
	for _, c := range cs {
		ps[c.Service] = c
	}
	views := make([]server.ServiceView, 0, len(svcs))
	for _, s := range svcs {
		c, ok := ps[s.Name]
		if !ok {
			c.State = "missing"
		}
		views = append(views, server.ServiceView{Name: s.Name, Box: s.Box, Kind: s.Kind, State: c.State, Health: c.Health})
	}
	return &server.StackView{Sim: st.Sim, DesignID: st.DesignID, Project: st.Project, Services: views, DefaultRequest: req}, nil
}
