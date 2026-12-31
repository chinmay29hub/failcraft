package main

import (
	"context"
	"errors"
	"fmt"
	"io"
	"os"
	"sync"

	"github.com/spf13/cobra"
	"golang.org/x/term"

	"github.com/chinmay29hub/failcraft/cli/internal/assets"
	"github.com/chinmay29hub/failcraft/cli/internal/docker"
	"github.com/chinmay29hub/failcraft/cli/internal/engine"
	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
)

var version = "dev"

type app struct {
	in          io.Reader
	out, errOut io.Writer
	interactive bool
	docker      docker.Client
	// migrate prepares the stock database of a fresh stack; tests replace it.
	migrate      func(ctx context.Context, superDSN, appPassword string) error
	migrateMySQL func(ctx context.Context, tech, rootDSN, appPassword string) error
	migrateDist  func(ctx context.Context, tech, adminDSN, appPassword string) error
	// lookup resolves --postgres hosts; inspectOwn, migrateOwn and purgeOwn reach an own instance. Tests replace them.
	lookup     flashsale.Lookup
	inspectOwn func(ctx context.Context, o flashsale.OwnPostgres) (flashsale.OwnFacts, error)
	migrateOwn func(ctx context.Context, o flashsale.OwnPostgres) error
	purgeOwn   func(ctx context.Context, o flashsale.OwnPostgres) error
	// the same for --mysql
	inspectOwnMySQL func(ctx context.Context, o flashsale.OwnMySQL) (flashsale.OwnMySQLFacts, error)
	migrateOwnMySQL func(ctx context.Context, o flashsale.OwnMySQL) error
	purgeOwnMySQL   func(ctx context.Context, o flashsale.OwnMySQL) error
	// engine returns the WASI engine, compiled on first use; nil means the default (embedded) one.
	engine func(context.Context) (*engine.Engine, error)
	// kube reaches failcraft's kind cluster on the Kubernetes target; nil fields mean the real thing.
	kube kubeSeams
}

// defaultEngine compiles the embedded engine once per process; the first call's error is kept.
var defaultEngine = sync.OnceValues(func() (*engine.Engine, error) {
	wasm, err := assets.EngineWasm()
	if err != nil {
		return nil, err
	}
	return engine.New(context.Background(), wasm)
})

func (a *app) eng(ctx context.Context) (*engine.Engine, error) {
	if a.engine != nil {
		return a.engine(ctx)
	}
	return defaultEngine()
}

func newApp() *app {
	return &app{
		in:           os.Stdin,
		out:          os.Stdout,
		errOut:       os.Stderr,
		interactive:  isTerminal(os.Stdin),
		docker:       docker.Client{Exec: docker.SystemExec},
		migrate:      flashsale.Migrate,
		migrateMySQL: flashsale.MigrateMySQLTech,
		migrateDist:  flashsale.MigrateDistributedPG,
		lookup:       flashsale.SystemLookup,
		inspectOwn:   flashsale.InspectOwn,
		migrateOwn:   flashsale.MigrateOwn,
		purgeOwn:     flashsale.PurgeOwn,

		inspectOwnMySQL: flashsale.InspectOwnMySQL,
		migrateOwnMySQL: flashsale.MigrateOwnMySQL,
		purgeOwnMySQL:   flashsale.PurgeOwnMySQL,
		engine:          func(context.Context) (*engine.Engine, error) { return defaultEngine() },
	}
}

// isTerminal reports whether f is a terminal. /dev/null is a character device too, so the mode alone is not enough.
func isTerminal(f *os.File) bool {
	fi, err := f.Stat()
	return err == nil && fi.Mode()&os.ModeCharDevice != 0 && term.IsTerminal(int(f.Fd()))
}

func newRootCmd(a *app) *cobra.Command {
	root := &cobra.Command{
		Use:           "failcraft",
		Version:       version,
		Args:          cobra.NoArgs, // unknown words are errors
		RunE:          func(cmd *cobra.Command, _ []string) error { return cmd.Help() },
		SilenceUsage:  true,
		SilenceErrors: true,
	}
	root.SetIn(a.in)
	root.SetOut(a.out)
	root.SetErr(a.errOut)
	root.AddCommand(newDoctorCmd(a), newUpCmd(a), newDownCmd(a), newPruneCmd(a), newListCmd(a), newRunCmd(a), newCalibrateCmd(a), newExportCmd(a), newUICmd(a))
	return root
}

type exitError struct {
	code int
	err  error
}

func (e exitError) Error() string {
	if e.err == nil {
		return fmt.Sprintf("exit status %d", e.code)
	}
	return e.err.Error()
}

func (e exitError) Unwrap() error { return e.err }

func exitCode(err error) int {
	if err == nil {
		return 0
	}
	if ee, ok := errors.AsType[exitError](err); ok {
		return ee.code
	}
	return 1
}

func run(args []string, a *app) int {
	root := newRootCmd(a)
	root.SetArgs(args)
	err := root.Execute()
	if err != nil {
		_, _ = fmt.Fprintln(a.errOut, "Error:", err)
	}
	return exitCode(err)
}
