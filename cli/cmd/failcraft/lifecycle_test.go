package main

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"maps"
	"net/netip"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"sync"
	"syscall"
	"testing"
	"time"

	"github.com/jackc/pgx/v5/pgconn"

	"github.com/chinmay29hub/failcraft/cli/internal/assets"
	"github.com/chinmay29hub/failcraft/cli/internal/docker"
	"github.com/chinmay29hub/failcraft/cli/internal/engine"
	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
	realrun "github.com/chinmay29hub/failcraft/cli/internal/run"
	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

// fakeDocker answers the read-only questions of a healthy machine and records every docker call.
type fakeDocker struct {
	mu       sync.Mutex
	calls    [][]string
	ps       string
	removeFn func(ref string) error
	upErr    error               // returned by every "compose … up"
	info     string              // `docker info` JSON; "" = healthyInfo
	hook     func(args []string) // sees every call
}

const healthyInfo = `{"ServerVersion":"29.8.2","NCPU":16,"MemTotal":34359738368,"Architecture":"aarch64"}`

func (f *fakeDocker) exec(_ context.Context, _ io.Writer, args ...string) ([]byte, error) {
	f.mu.Lock()
	defer f.mu.Unlock()
	f.calls = append(f.calls, args)
	if f.hook != nil {
		f.hook(args)
	}
	switch args[0] {
	case "info":
		if f.info != "" {
			return []byte(f.info), nil
		}
		return []byte(healthyInfo), nil
	case "compose":
		if args[1] == "version" {
			return []byte("v5.5.0\n"), nil
		}
		if slices.Contains(args, "ps") {
			return []byte(f.ps), nil
		}
		if f.upErr != nil && slices.Contains(args, "up") {
			return nil, f.upErr
		}
	case "image":
		if args[1] == "rm" && f.removeFn != nil {
			return nil, f.removeFn(args[2])
		}
		return []byte("sha256:abc\n"), nil
	}
	return nil, nil
}

// composeCalls are the calls that change the stack.
func (f *fakeDocker) composeCalls() [][]string {
	f.mu.Lock()
	defer f.mu.Unlock()
	var out [][]string
	for _, c := range f.calls {
		if c[0] == "compose" && (slices.Contains(c, "up") || slices.Contains(c, "down")) {
			out = append(out, c)
		}
	}
	return out
}

const psWithPostgres = `{"Service":"pg","State":"running","Health":"healthy","Publishers":[{"URL":"127.0.0.1","TargetPort":5432,"PublishedPort":55001,"Protocol":"tcp"}]}
{"Service":"lb","State":"running","Health":"starting","Publishers":[{"URL":"127.0.0.1","TargetPort":8080,"PublishedPort":55002,"Protocol":"tcp"}]}
`

type migration struct{ dsn, appPassword string }

// lifeEnv is a non-interactive app over a temp FAILCRAFT_HOME, a fake Docker and a recording migrate.
type lifeEnv struct {
	a           *app
	docker      *fakeDocker
	home        string
	migrations  []migration
	out, errOut *bytes.Buffer
}

func newLifeEnv(t *testing.T) *lifeEnv {
	t.Helper()
	e := &lifeEnv{home: t.TempDir(), docker: &fakeDocker{ps: psWithPostgres}}
	t.Setenv("FAILCRAFT_HOME", e.home)
	t.Setenv("FAILCRAFT_PROJECT", "")
	e.out, e.errOut = &bytes.Buffer{}, &bytes.Buffer{}
	e.a = &app{in: strings.NewReader(""), out: e.out, errOut: e.errOut, docker: docker.Client{Exec: e.docker.exec}}
	e.a.kube.kind = &fakeKind{} // no kind cluster: `down` without state stays on Compose
	e.a.migrate = func(_ context.Context, dsn, pw string) error {
		e.migrations = append(e.migrations, migration{dsn, pw})
		e.docker.mu.Lock()
		e.docker.calls = append(e.docker.calls, []string{"<migrate>"})
		e.docker.mu.Unlock()
		return nil
	}
	return e
}

func TestUpRefusesNonInteractiveWithoutYes(t *testing.T) {
	e := newLifeEnv(t)
	if code := run([]string{"up", "flashsale"}, e.a); code != 2 {
		t.Fatalf("exit %d", code)
	}
	if !strings.Contains(e.errOut.String(), "pass --yes to confirm non-interactively") {
		t.Fatalf("stderr: %s", e.errOut)
	}
	if _, err := os.Stat(filepath.Join(e.home, "stacks")); !os.IsNotExist(err) {
		t.Fatalf("something was written: %v", err)
	}
	if n := len(e.docker.composeCalls()); n != 0 {
		t.Fatalf("compose changed the stack %d times", n)
	}
}

func TestUpReusesSecrets(t *testing.T) {
	e := newLifeEnv(t)
	for range 2 {
		if code := run([]string{"up", "flashsale", "--yes", "--no-ui"}, e.a); code != 0 {
			t.Fatalf("exit %d, stderr: %s", code, e.errOut)
		}
	}
	if len(e.migrations) != 2 || e.migrations[0] != e.migrations[1] {
		t.Fatalf("secrets changed between ups: %+v", e.migrations)
	}
	st, err := stack.LoadState(e.home, "flashsale")
	if err != nil {
		t.Fatal(err)
	}
	if st.Secrets.PGApp != e.migrations[0].appPassword || !strings.Contains(e.migrations[0].dsn, st.Secrets.PGSuper+"@127.0.0.1:55001/failcraft") {
		t.Fatalf("state %+v does not match the migration %+v", st.Secrets, e.migrations[0])
	}
	if st.DesignID != "01-naive-rmw" || st.Project != "failcraft-flashsale" || st.CreatedAt.IsZero() || !json.Valid(st.Design) {
		t.Fatalf("state: %+v", st)
	}
	cs, err := os.ReadFile(stack.ComposePath(e.home, "flashsale"))
	if err != nil || !strings.Contains(string(cs), st.Secrets.PGSuper) {
		t.Fatalf("compose.json missing or without the password: %v", err)
	}
	// Each up starts Postgres alone, migrates, then starts everything.
	ups := e.docker.composeCalls()
	if len(ups) != 4 || ups[0][len(ups[0])-1] != "pg" || slices.Contains(ups[1], "pg") ||
		!slices.Contains(ups[1], "--remove-orphans") || !slices.Contains(ups[1], stack.ComposePath(e.home, "flashsale")) {
		t.Fatalf("compose calls: %v", ups)
	}
	var steps []string
	for _, c := range e.docker.calls {
		switch {
		case c[0] == "<migrate>":
			steps = append(steps, "migrate")
		case c[0] == "compose" && slices.Contains(c, "up"):
			steps = append(steps, map[bool]string{true: "up pg", false: "up all"}[c[len(c)-1] == "pg"])
		}
	}
	if got := strings.Join(steps[:3], ","); got != "up pg,migrate,up all" {
		t.Fatalf("order of steps: %v", steps)
	}
	if strings.Contains(e.out.String(), st.Secrets.PGSuper) || strings.Contains(e.out.String(), st.Secrets.PGApp) ||
		strings.Contains(e.errOut.String(), st.Secrets.PGApp) {
		t.Fatalf("a password was printed:\n%s", e.out)
	}
	if !strings.Contains(e.out.String(), "127.0.0.1:55002") {
		t.Fatalf("endpoints missing:\n%s", e.out)
	}
}

func TestUpRejectsSimulationOnlyDesign(t *testing.T) {
	e := newLifeEnv(t)
	design := filepath.Join(t.TempDir(), "d.json")
	if err := os.WriteFile(design, []byte(`{"boxes":[{"id":"cache","kind":"valkey"}],"links":[]}`), 0o600); err != nil {
		t.Fatal(err)
	}
	if code := run([]string{"up", "flashsale", "--yes", "--design", design}, e.a); code != 1 {
		t.Fatalf("exit %d", code)
	}
	if !strings.Contains(e.errOut.String(), "box cache: kind valkey") {
		t.Fatalf("stderr lacks the box:\n%s", e.errOut)
	}
	if len(e.docker.calls) != 0 {
		t.Fatalf("docker was called: %v", e.docker.calls)
	}
	if _, err := os.Stat(filepath.Join(e.home, "stacks")); !os.IsNotExist(err) {
		t.Fatalf("something was written: %v", err)
	}
}

func TestUpRejectsOtherTargetsAndSims(t *testing.T) {
	e := newLifeEnv(t)
	if code := run([]string{"up", "flashsale", "--yes", "--target", "nomad"}, e.a); code != 1 || !strings.Contains(e.errOut.String(), `unknown target "nomad"`) {
		t.Fatalf("nomad: exit %d, stderr %s", code, e.errOut)
	}
	if code := run([]string{"up", "nope", "--yes"}, e.a); code != 1 {
		t.Fatalf("unknown sim: exit %d", code)
	}
	if len(e.docker.calls) != 0 {
		t.Fatalf("docker was called: %v", e.docker.calls)
	}
}

func TestUpAuthFailureHintsAtPurge(t *testing.T) {
	e := newLifeEnv(t)
	e.a.migrate = func(context.Context, string, string) error {
		return &pgconn.PgError{Code: "28P01", Message: "password authentication failed"}
	}
	if code := run([]string{"up", "flashsale", "--yes"}, e.a); code != 1 {
		t.Fatalf("exit %d", code)
	}
	if !strings.Contains(e.errOut.String(), "failcraft down --purge") {
		t.Fatalf("no hint:\n%s", e.errOut)
	}
}

func TestDownWorksWithoutState(t *testing.T) {
	e := newLifeEnv(t)
	if code := run([]string{"down"}, e.a); code != 0 {
		t.Fatalf("exit %d, stderr: %s", code, e.errOut)
	}
	want := []string{"compose", "--project-directory", filepath.Join(e.home, "stacks", "flashsale"), "-p", "failcraft-flashsale", "down", "--remove-orphans"}
	if got := e.docker.composeCalls(); len(got) != 1 || !slices.Equal(got[0], want) {
		t.Fatalf("calls: %v", got)
	}
}

// After `FAILCRAFT_PROJECT=failcraft-x failcraft up`, a plain `down` still stops project failcraft-x.
func TestDownUsesTheStateFileProject(t *testing.T) {
	e := newLifeEnv(t)
	if err := stack.SaveState(e.home, stack.State{Sim: "flashsale", Project: "failcraft-x"}); err != nil {
		t.Fatal(err)
	}
	if code := run([]string{"down"}, e.a); code != 0 {
		t.Fatalf("exit %d, stderr: %s", code, e.errOut)
	}
	if got := e.docker.composeCalls(); len(got) != 1 || !slices.Contains(got[0], "failcraft-x") {
		t.Fatalf("calls: %v", got)
	}
}

func TestDownRefusesAForeignProjectInState(t *testing.T) {
	e := newLifeEnv(t)
	if err := stack.SaveState(e.home, stack.State{Sim: "flashsale", Project: "myapp"}); err != nil {
		t.Fatal(err)
	}
	if code := run([]string{"down", "--purge", "--yes"}, e.a); code == 0 || len(e.docker.composeCalls()) != 0 {
		t.Fatalf("exit %d, calls %v", code, e.docker.composeCalls())
	}
	if _, err := stack.LoadState(e.home, "flashsale"); err != nil {
		t.Fatalf("state removed: %v", err)
	}
}

func TestDownPurgeNeedsConfirmationAndRemovesState(t *testing.T) {
	e := newLifeEnv(t)
	if err := stack.SaveState(e.home, stack.State{Sim: "flashsale", Project: "failcraft-flashsale"}); err != nil {
		t.Fatal(err)
	}
	if code := run([]string{"down", "--purge"}, e.a); code != 2 || len(e.docker.composeCalls()) != 0 {
		t.Fatalf("without --yes: exit %d, calls %v", code, e.docker.composeCalls())
	}
	if code := run([]string{"down", "--purge", "--yes"}, e.a); code != 0 {
		t.Fatalf("exit %d, stderr: %s", code, e.errOut)
	}
	if got := e.docker.composeCalls(); len(got) != 1 || !slices.Contains(got[0], "-v") {
		t.Fatalf("calls: %v", got)
	}
	if _, err := stack.LoadState(e.home, "flashsale"); !errors.Is(err, stack.ErrNoStack) {
		t.Fatalf("state survived --purge: %v", err)
	}
}

func TestDownAnswerNoKeepsEverything(t *testing.T) {
	e := newLifeEnv(t)
	e.a.interactive = true
	e.a.in = strings.NewReader("n\n")
	if err := stack.SaveState(e.home, stack.State{Sim: "flashsale"}); err != nil {
		t.Fatal(err)
	}
	if code := run([]string{"down", "--purge"}, e.a); code == 0 || len(e.docker.composeCalls()) != 0 {
		t.Fatalf("exit %d, calls %v", code, e.docker.composeCalls())
	}
	if _, err := stack.LoadState(e.home, "flashsale"); err != nil {
		t.Fatalf("state removed: %v", err)
	}
}

func TestPruneRemovesPresentImagesAndContinuesOnError(t *testing.T) {
	e := newLifeEnv(t)
	e.docker.removeFn = func(ref string) error {
		if strings.Contains(ref, "postgres") {
			return errors.New("image is being used by a container")
		}
		return nil
	}
	if code := run([]string{"prune"}, e.a); code != 2 {
		t.Fatalf("without --yes: exit %d", code)
	}
	if code := run([]string{"prune", "--yes"}, e.a); code != 1 {
		t.Fatalf("exit %d, stderr: %s", code, e.errOut)
	}
	var removed []string
	for _, c := range e.docker.calls {
		if c[0] == "image" && c[1] == "rm" {
			removed = append(removed, c[2])
		}
	}
	if !slices.ContainsFunc(removed, func(r string) bool { return strings.Contains(r, "postgres") }) ||
		!slices.ContainsFunc(removed, func(r string) bool { return strings.Contains(r, "toxiproxy") }) ||
		!slices.Contains(removed, "failcraft-services:dev") {
		t.Fatalf("removed %v", removed)
	}
	if !strings.Contains(e.errOut.String(), "being used") {
		t.Fatalf("the failure was not reported:\n%s", e.errOut)
	}
}

func TestListShowsSimsDesignsAndStack(t *testing.T) {
	e := newLifeEnv(t)
	if code := run([]string{"list"}, e.a); code != 0 {
		t.Fatalf("exit %d, stderr: %s", code, e.errOut)
	}
	for _, want := range []string{"SIMS", "flashsale", "DESIGNS", "01-naive-rmw", "real", "STACK", "no stack is up"} {
		if !strings.Contains(e.out.String(), want) {
			t.Errorf("output lacks %q:\n%s", want, e.out)
		}
	}
	e.out.Reset()
	if err := stack.SaveState(e.home, stack.State{Sim: "flashsale", DesignID: "01-naive-rmw", CreatedAt: time.Now().Add(-90 * time.Minute)}); err != nil {
		t.Fatal(err)
	}
	if code := run([]string{"list"}, e.a); code != 0 {
		t.Fatalf("exit %d, stderr: %s", code, e.errOut)
	}
	if !strings.Contains(e.out.String(), "up 1h30m, 1/2 healthy") || !strings.Contains(e.out.String(), "01-naive-rmw") {
		t.Fatalf("stack line missing:\n%s", e.out)
	}
}

func TestUpRejectsInvalidDesignViaEngine(t *testing.T) {
	e := newLifeEnv(t)
	simFS, err := assets.Sim("flashsale")
	if err != nil {
		t.Fatal(err)
	}
	_, raw, err := flashsale.ResolveDesign(simFS, "1")
	if err != nil {
		t.Fatal(err)
	}
	var d map[string]any
	if err := json.Unmarshal(raw, &d); err != nil {
		t.Fatal(err)
	}
	d["boxes"].([]any)[2].(map[string]any)["replicas"] = 0
	b, _ := json.Marshal(d)
	design := filepath.Join(t.TempDir(), "d.json")
	if err := os.WriteFile(design, b, 0o600); err != nil {
		t.Fatal(err)
	}
	if code := run([]string{"up", "flashsale", "--yes", "--design", design}, e.a); code != 1 {
		t.Fatalf("exit %d", code)
	}
	if !strings.Contains(e.errOut.String(), "checkout: replicas must be > 0") {
		t.Fatalf("stderr lacks the engine's message:\n%s", e.errOut)
	}
	if len(e.docker.calls) != 0 {
		t.Fatalf("docker was called: %v", e.docker.calls)
	}
	if _, err := os.Stat(filepath.Join(e.home, "stacks")); !os.IsNotExist(err) {
		t.Fatalf("something was written: %v", err)
	}
}

func TestRunWithoutStack(t *testing.T) {
	e := newLifeEnv(t)
	if code := run([]string{"run"}, e.a); code != 1 || !strings.Contains(e.errOut.String(), "no stack is up: run `failcraft up flashsale`") {
		t.Fatalf("exit %d, stderr: %s", code, e.errOut)
	}
}

func TestListShowsRunsAndExportWritesThem(t *testing.T) {
	e := newLifeEnv(t)
	sim := `{"checks":[{"id":"oversold","status":"pass","value":0,"witnesses":[]}]}`
	rf := engine.RunFile{SchemaVersion: 1, Mode: "real", Request: engine.RunRequest{Seed: "000000000000002a"},
		Summary: engine.RunSummary{SimSummary: json.RawMessage(sim)}}
	id, err := realrun.Save(e.home, rf, nil, "01-naive-rmw")
	if err != nil {
		t.Fatal(err)
	}
	if code := run([]string{"list"}, e.a); code != 0 || !strings.Contains(e.out.String(), "RUNS") || !strings.Contains(e.out.String(), id+"  oversold=pass") {
		t.Fatalf("list: exit %d\n%s", code, e.out)
	}
	out := filepath.Join(t.TempDir(), "r.gz")
	e.out.Reset()
	if code := run([]string{"export", "latest", "-o", out}, e.a); code != 0 {
		t.Fatalf("export: exit %d, stderr: %s", code, e.errOut)
	}
	want, _ := realrun.Open(e.home, id)
	if got, err := os.ReadFile(out); err != nil || !bytes.Equal(got, want) { //nolint:gosec // a temp path of this test
		t.Fatalf("exported file differs: %v", err)
	}
	if code := run([]string{"export", "../etc/passwd"}, e.a); code != 1 {
		t.Fatalf("export of a bad id: exit %d", code)
	}
}

// `run` unpauses and starts containers on its own: it must never reach a project that is not failcraft's,
// even from a stack.json written before the prefix rule.
func TestRunRefusesAForeignProjectInState(t *testing.T) {
	e := newLifeEnv(t)
	if err := stack.SaveState(e.home, stack.State{Sim: "flashsale", Project: "myapp"}); err != nil {
		t.Fatal(err)
	}
	if code := run([]string{"run"}, e.a); code != 2 || !strings.Contains(e.errOut.String(), `invalid project name "myapp"`) {
		t.Fatalf("exit %d, stderr: %s", code, e.errOut)
	}
	if len(e.docker.calls) != 0 {
		t.Fatalf("docker was called: %v", e.docker.calls)
	}
}

// A stack.json that does not parse must not block `down --purge`, the remedy for a broken stack.
func TestDownPurgeWorksWithACorruptState(t *testing.T) {
	e := newLifeEnv(t)
	dir := stack.Dir(e.home, "flashsale")
	if err := os.MkdirAll(dir, 0o700); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(dir, "stack.json"), []byte("{not json"), 0o600); err != nil {
		t.Fatal(err)
	}
	if code := run([]string{"down", "--purge", "--yes"}, e.a); code != 0 {
		t.Fatalf("exit %d, stderr: %s", code, e.errOut)
	}
	if got := e.docker.composeCalls(); len(got) != 1 || !slices.Contains(got[0], "failcraft-flashsale") || !slices.Contains(got[0], "-v") {
		t.Fatalf("calls: %v", got)
	}
	if !strings.Contains(e.errOut.String(), "warning") || !strings.Contains(e.errOut.String(), "using project failcraft-flashsale") {
		t.Fatalf("no warning:\n%s", e.errOut)
	}
	if _, err := os.Stat(filepath.Join(dir, "stack.json")); !os.IsNotExist(err) {
		t.Fatalf("corrupt state survived --purge: %v", err)
	}
	// The prefix rule still holds when the file cannot name the project.
	t.Setenv("FAILCRAFT_PROJECT", "myapp")
	e.docker.calls = nil
	if code := run([]string{"down", "--yes"}, e.a); code == 0 || len(e.docker.composeCalls()) != 0 {
		t.Fatalf("exit %d, calls %v", code, e.docker.calls)
	}
}

// Every Compose call of up, list, ui and run's stackDeps runs in the stack directory (--project-directory),
// so the caller's working directory or a compose.yaml found there is never used.
func TestCommandsPinTheStackDirectory(t *testing.T) {
	simFS, err := assets.Sim(flashsale.SimID)
	if err != nil {
		t.Fatal(err)
	}
	id, design, err := flashsale.ResolveDesign(simFS, "1")
	if err != nil {
		t.Fatal(err)
	}
	for name, do := range map[string]func(e *lifeEnv, t *testing.T){
		"up": func(e *lifeEnv, t *testing.T) {
			if code := run([]string{"up", "flashsale", "--yes", "--no-ui"}, e.a); code != 0 {
				t.Fatalf("exit %d, stderr: %s", code, e.errOut)
			}
		},
		"list": func(e *lifeEnv, t *testing.T) {
			if code := run([]string{"list"}, e.a); code != 0 {
				t.Fatalf("exit %d, stderr: %s", code, e.errOut)
			}
		},
		"ui": func(e *lifeEnv, t *testing.T) {
			if _, err := e.a.stackView(t.Context(), flashsale.SimID); err != nil {
				t.Fatal(err)
			}
		},
		"stackDeps": func(e *lifeEnv, t *testing.T) {
			ctx, cancel := context.WithTimeout(t.Context(), 2*time.Second)
			defer cancel()
			_, _, _, _ = e.a.stackDeps(ctx, flashsale.SimID) // fails on the fake ps: only the calls matter
		},
	} {
		t.Run(name, func(t *testing.T) {
			e := newLifeEnv(t)
			if err := stack.SaveState(e.home, stack.State{Sim: flashsale.SimID, DesignID: id, Project: "failcraft-flashsale", Design: design,
				Secrets: stack.Secrets{PGSuper: strings.Repeat("a", 32), PGApp: strings.Repeat("b", 32)}, CreatedAt: time.Now()}); err != nil {
				t.Fatal(err)
			}
			do(e, t)
			dir := stack.Dir(e.home, flashsale.SimID)
			n := 0
			for _, c := range e.docker.calls {
				if c[0] != "compose" || c[1] == "version" {
					continue
				}
				n++
				if c[1] != "--project-directory" || c[2] != dir {
					t.Errorf("compose call without the stack directory: %v", c)
				}
			}
			if n == 0 {
				t.Fatal("no compose call was made")
			}
		})
	}
}

const (
	ownPassword = "s3cretpw"
	ownDSN      = "postgres://u:" + ownPassword + "@127.0.0.1:5432/d?sslmode=disable"
)

// ownFakes counts the own-instance calls; migrate and purge are also recorded in the docker call log, for order.
type ownFakes struct {
	facts                   flashsale.OwnFacts
	purgeErr                error
	inspect, migrate, purge int
}

// withOwn replaces the own-instance functions of e's app with fakes over a usable PostgreSQL 16 server.
func (e *lifeEnv) withOwn() *ownFakes {
	f := &ownFakes{facts: flashsale.OwnFacts{User: "u", Database: "d", ServerVersion: "16.4", VersionNum: 160004,
		MaxConnections: 100, Connections: 7, CanCreate: true, Schema: flashsale.SchemaAbsent}}
	record := func(step string) {
		e.docker.mu.Lock()
		defer e.docker.mu.Unlock()
		e.docker.calls = append(e.docker.calls, []string{step})
	}
	e.a.lookup = func(context.Context, string) ([]netip.Addr, error) { return nil, errors.New("no lookups in tests") }
	e.a.inspectOwn = func(context.Context, flashsale.OwnPostgres) (flashsale.OwnFacts, error) {
		f.inspect++
		return f.facts, nil
	}
	e.a.migrateOwn = func(context.Context, flashsale.OwnPostgres) error {
		f.migrate++
		record("<migrateOwn>")
		return nil
	}
	e.a.purgeOwn = func(context.Context, flashsale.OwnPostgres) error {
		f.purge++
		record("<purgeOwn>")
		return f.purgeErr
	}
	return f
}

func (e *lifeEnv) assertNothingWritten(t *testing.T) {
	t.Helper()
	if _, err := os.Stat(filepath.Join(e.home, "stacks")); !os.IsNotExist(err) {
		t.Fatalf("something was written: %v", err)
	}
}

func (e *lifeEnv) assertNoPassword(t *testing.T, pw string) {
	t.Helper()
	if strings.Contains(e.out.String(), pw) || strings.Contains(e.errOut.String(), pw) {
		t.Fatalf("the password was printed:\nstdout:\n%s\nstderr:\n%s", e.out, e.errOut)
	}
}

// steps lists the docker calls that change something, in order: "up", "up <service>", "down", or a recorded step.
func (e *lifeEnv) steps() []string {
	var out []string
	for _, c := range e.docker.calls {
		switch {
		case strings.HasPrefix(c[0], "<"):
			out = append(out, c[0])
		case c[0] == "compose" && slices.Contains(c, "up"):
			if last := c[len(c)-1]; last != "--remove-orphans" {
				out = append(out, "up "+last)
			} else {
				out = append(out, "up")
			}
		case c[0] == "compose" && slices.Contains(c, "down"):
			out = append(out, "down")
		}
	}
	return out
}

func TestUpOwnRefusesPublicHostWithExit2(t *testing.T) {
	e := newLifeEnv(t)
	f := e.withOwn()
	if code := run([]string{"up", "flashsale", "--yes", "--no-ui", "--postgres", "postgres://u:pw@8.8.8.8/d"}, e.a); code != 2 {
		t.Fatalf("exit %d, stderr: %s", code, e.errOut)
	}
	if !strings.Contains(e.errOut.String(), "not a loopback or private address") {
		t.Fatalf("stderr: %s", e.errOut)
	}
	e.assertNothingWritten(t)
	e.assertNoPassword(t, "pw")
	if len(e.docker.calls) != 0 || f.inspect != 0 {
		t.Fatalf("docker calls %v, inspections %d", e.docker.calls, f.inspect)
	}
}

func TestUpOwnRefusesForeignSchema(t *testing.T) {
	e := newLifeEnv(t)
	f := e.withOwn()
	f.facts.Schema = flashsale.SchemaForeign
	if code := run([]string{"up", "flashsale", "--yes", "--no-ui", "--postgres", ownDSN}, e.a); code != 2 {
		t.Fatalf("exit %d, stderr: %s", code, e.errOut)
	}
	if !strings.Contains(e.errOut.String(), "was not created by Failcraft") {
		t.Fatalf("stderr: %s", e.errOut)
	}
	if f.inspect != 1 || f.migrate != 0 || len(e.docker.calls) != 0 {
		t.Fatalf("inspect %d, migrate %d, docker calls %v", f.inspect, f.migrate, e.docker.calls)
	}
	e.assertNothingWritten(t)
}

func TestUpOwnShowsPlanAndAsks(t *testing.T) {
	e := newLifeEnv(t)
	f := e.withOwn()
	f.facts.Connections = 85 // 15 free; preset 01's pools need 2×10 + 2
	e.a.interactive = true
	e.a.in = strings.NewReader("n\n")
	if code := run([]string{"up", "flashsale", "--no-ui", "--postgres", ownDSN}, e.a); code != 1 || !strings.Contains(e.errOut.String(), "cancelled") {
		t.Fatalf("exit %d, stderr: %s", code, e.errOut)
	}
	for _, want := range []string{
		"own postgres  u@127.0.0.1:5432/d (PostgreSQL 16.4)",
		"  creates     schema failcraft_flashsale (tables skus, orders, idempotency_keys); nothing else is touched",
		"  saved       the connection string, in " + filepath.Join(e.home, "stacks", "flashsale", "stack.json") + " (mode 0600)",
		"  note        the design's max_connections (100) and cpu_cores (4) are not applied to your server (max_connections 100, 85 in use)",
		"  warning     the checkout pools and Failcraft need up to 22 connections, but your server has 15 free",
		"Create schema failcraft_flashsale in d on 127.0.0.1:5432 and start ",
	} {
		if !strings.Contains(e.out.String(), want) {
			t.Errorf("stdout lacks %q:\n%s", want, e.out)
		}
	}
	e.assertNothingWritten(t)
	e.assertNoPassword(t, ownPassword)
	if f.migrate != 0 || len(e.docker.composeCalls()) != 0 {
		t.Fatalf("migrate %d, compose calls %v", f.migrate, e.docker.composeCalls())
	}
}

func TestUpOwnStartsNoPostgresContainer(t *testing.T) {
	e := newLifeEnv(t)
	f := e.withOwn()
	if code := run([]string{"up", "flashsale", "--yes", "--no-ui", "--postgres", ownDSN}, e.a); code != 0 {
		t.Fatalf("exit %d, stderr: %s", code, e.errOut)
	}
	if got := strings.Join(e.steps(), ","); got != "<migrateOwn>,up" {
		t.Fatalf("steps: %s", got)
	}
	if f.migrate != 1 || len(e.migrations) != 0 {
		t.Fatalf("migrateOwn %d, docker migrations %v", f.migrate, e.migrations)
	}
	if strings.Contains(e.out.String(), "warning") {
		t.Fatalf("unexpected pool warning:\n%s", e.out)
	}
	st, err := stack.LoadState(e.home, "flashsale")
	if err != nil || st.OwnPostgres != ownDSN {
		t.Fatalf("state %+v, %v", st, err)
	}
	b, err := os.ReadFile(stack.ComposePath(e.home, "flashsale"))
	if err != nil {
		t.Fatal(err)
	}
	var compose struct{ Services map[string]json.RawMessage }
	if err := json.Unmarshal(b, &compose); err != nil {
		t.Fatal(err)
	}
	if _, ok := compose.Services["pg"]; ok || len(compose.Services) == 0 {
		t.Fatalf("compose services: %v", slices.Collect(maps.Keys(compose.Services)))
	}
	e.assertNoPassword(t, ownPassword)
}

func TestUpOwnComposeFailureHintsAndKeepsState(t *testing.T) {
	e := newLifeEnv(t)
	e.withOwn()
	e.docker.upErr = errors.New("container checkout-1 is unhealthy")
	if code := run([]string{"up", "flashsale", "--yes", "--no-ui", "--postgres", ownDSN}, e.a); code != 1 {
		t.Fatalf("exit %d, stderr: %s", code, e.errOut)
	}
	for _, want := range []string{"checkout-1 is unhealthy", "could not reach host.docker.internal:5432", "listen_addresses", "172.16.0.0/12"} {
		if !strings.Contains(e.errOut.String(), want) {
			t.Errorf("stderr lacks %q:\n%s", want, e.errOut)
		}
	}
	if st, err := stack.LoadState(e.home, "flashsale"); err != nil || st.OwnPostgres != ownDSN {
		t.Fatalf("state %+v, %v", st, err)
	}
}

func TestUpRefusesOtherTarget(t *testing.T) {
	for name, tc := range map[string]struct {
		saved string
		args  []string
		want  string
	}{
		"docker then own":    {"", []string{"--postgres", ownDSN}, "a stack is already up (docker postgres): run failcraft down --purge first"},
		"own then docker":    {ownDSN, nil, "a stack is already up (u@127.0.0.1:5432/d): run failcraft down --purge first"},
		"own then other own": {ownDSN, []string{"--postgres", "postgres://u:x@10.0.0.7/d"}, "a stack is already up (u@127.0.0.1:5432/d): run failcraft down --purge first"},
	} {
		t.Run(name, func(t *testing.T) {
			e := newLifeEnv(t)
			f := e.withOwn()
			if err := stack.SaveState(e.home, stack.State{Sim: "flashsale", Project: "failcraft-flashsale", OwnPostgres: tc.saved}); err != nil {
				t.Fatal(err)
			}
			if code := run(append([]string{"up", "flashsale", "--yes", "--no-ui"}, tc.args...), e.a); code != 1 {
				t.Fatalf("exit %d, stderr: %s", code, e.errOut)
			}
			if !strings.Contains(e.errOut.String(), tc.want) {
				t.Fatalf("stderr: %s", e.errOut)
			}
			e.assertNoPassword(t, ownPassword)
			if len(e.docker.composeCalls()) != 0 || f.migrate != 0 {
				t.Fatalf("compose calls %v, migrate %d", e.docker.composeCalls(), f.migrate)
			}
		})
	}
}

func TestDownPurgeOwnDropsSchema(t *testing.T) {
	e := newLifeEnv(t)
	f := e.withOwn()
	if err := stack.SaveState(e.home, stack.State{Sim: "flashsale", Project: "failcraft-flashsale", OwnPostgres: ownDSN}); err != nil {
		t.Fatal(err)
	}
	e.a.interactive = true
	e.a.in = strings.NewReader("y\n")
	if code := run([]string{"down", "--purge"}, e.a); code != 0 {
		t.Fatalf("exit %d, stderr: %s", code, e.errOut)
	}
	if !strings.Contains(e.out.String(), "delete all flashsale data, including schema failcraft_flashsale in d on 127.0.0.1:5432? [y/N] ") {
		t.Fatalf("prompt:\n%s", e.out)
	}
	if got := strings.Join(e.steps(), ","); got != "down,<purgeOwn>" || f.purge != 1 {
		t.Fatalf("steps %s, purges %d", got, f.purge)
	}
	if _, err := stack.LoadState(e.home, "flashsale"); !errors.Is(err, stack.ErrNoStack) {
		t.Fatalf("state survived --purge: %v", err)
	}
	e.assertNoPassword(t, ownPassword)
}

func TestDownPurgeOwnFailureKeepsState(t *testing.T) {
	e := newLifeEnv(t)
	f := e.withOwn()
	f.purgeErr = errors.New("connect to u@127.0.0.1:5432/d: connection refused")
	if err := stack.SaveState(e.home, stack.State{Sim: "flashsale", Project: "failcraft-flashsale", OwnPostgres: ownDSN}); err != nil {
		t.Fatal(err)
	}
	if code := run([]string{"down", "--purge", "--yes"}, e.a); code != 1 {
		t.Fatalf("exit %d, stderr: %s", code, e.errOut)
	}
	if !strings.Contains(e.errOut.String(), "connection refused; drop it by hand: DROP SCHEMA failcraft_flashsale CASCADE;") {
		t.Fatalf("stderr: %s", e.errOut)
	}
	if _, err := stack.LoadState(e.home, "flashsale"); err != nil {
		t.Fatalf("state removed: %v", err)
	}
}

// A schema that turned foreign is refused (exit 2) and kept, and the hint never suggests dropping it.
func TestDownPurgeOwnRefusalNeverSuggestsDrop(t *testing.T) {
	e := newLifeEnv(t)
	f := e.withOwn()
	f.purgeErr = fmt.Errorf("schema failcraft_flashsale was not created by Failcraft: %w", flashsale.ErrOwnRefused)
	if err := stack.SaveState(e.home, stack.State{Sim: "flashsale", Project: "failcraft-flashsale", OwnPostgres: ownDSN}); err != nil {
		t.Fatal(err)
	}
	if code := run([]string{"down", "--purge", "--yes"}, e.a); code != 2 || strings.Contains(e.errOut.String(), "DROP SCHEMA") {
		t.Fatalf("exit %d, stderr: %s", code, e.errOut)
	}
	if _, err := stack.LoadState(e.home, "flashsale"); err != nil {
		t.Fatalf("state removed: %v", err)
	}
}

func TestDownWithoutPurgeNeverTouchesOwn(t *testing.T) {
	e := newLifeEnv(t)
	f := e.withOwn()
	if err := stack.SaveState(e.home, stack.State{Sim: "flashsale", Project: "failcraft-flashsale", OwnPostgres: ownDSN}); err != nil {
		t.Fatal(err)
	}
	if code := run([]string{"down"}, e.a); code != 0 {
		t.Fatalf("exit %d, stderr: %s", code, e.errOut)
	}
	if f.purge != 0 || f.inspect != 0 || f.migrate != 0 {
		t.Fatalf("purge %d, inspect %d, migrate %d", f.purge, f.inspect, f.migrate)
	}
	if got := strings.Join(e.steps(), ","); got != "down" {
		t.Fatalf("steps: %s", got)
	}
	if _, err := stack.LoadState(e.home, "flashsale"); err != nil {
		t.Fatalf("state removed: %v", err)
	}
}

func TestUpInterruptStopsThePartialStack(t *testing.T) {
	e := newLifeEnv(t)
	e.a.docker.Exec = func(ctx context.Context, w io.Writer, args ...string) ([]byte, error) {
		if args[0] == "compose" && slices.Contains(args, "up") && args[len(args)-1] != "pg" {
			_ = syscall.Kill(os.Getpid(), syscall.SIGINT) // Ctrl-C while the full stack comes up
			<-ctx.Done()
			return nil, ctx.Err()
		}
		return e.docker.exec(ctx, w, args...)
	}
	if code := run([]string{"up", "flashsale", "--yes", "--no-ui"}, e.a); code == 0 {
		t.Fatal("an interrupted up exited 0")
	}
	calls := e.docker.composeCalls()
	last := calls[len(calls)-1]
	if !slices.Contains(last, "down") || slices.Contains(last, "-v") {
		t.Fatalf("last compose call %v, want down without -v", last)
	}
	if !strings.Contains(e.errOut.String(), "partial stack was stopped") {
		t.Fatalf("stderr: %s", e.errOut)
	}
	if _, err := stack.LoadState(e.home, "flashsale"); err != nil {
		t.Fatalf("state must survive for `down`: %v", err)
	}
}
