package docker

import (
	"bytes"
	"context"
	"errors"
	"io"
	"os"
	"path/filepath"
	"reflect"
	"slices"
	"testing"
)

// fake records the argv of each call and answers with canned output.
type fake struct {
	calls [][]string
	out   string
	err   error
}

func (f *fake) exec(_ context.Context, _ io.Writer, args ...string) ([]byte, error) {
	f.calls = append(f.calls, args)
	return []byte(f.out), f.err
}

func TestInfoParsesDockerJSON(t *testing.T) {
	f := &fake{out: `{"ServerVersion":"29.8.2","NCPU":10,"MemTotal":8319426560,"Architecture":"aarch64","OperatingSystem":"OrbStack","OSType":"linux","Other":{"x":1}}`}
	got, err := Client{Exec: f.exec}.Info(t.Context())
	if err != nil {
		t.Fatal(err)
	}
	want := Info{ServerVersion: "29.8.2", NCPU: 10, MemTotal: 8319426560, Architecture: "aarch64", OperatingSystem: "OrbStack", OSType: "linux"}
	if got != want {
		t.Fatalf("got %+v, want %+v", got, want)
	}
	if !slices.Equal(f.calls[0], []string{"info", "--format", "{{json .}}"}) {
		t.Fatalf("argv %v", f.calls[0])
	}
}

func TestInfoReturnsExecError(t *testing.T) {
	boom := errors.New("daemon down")
	if _, err := (Client{Exec: (&fake{err: boom}).exec}).Info(t.Context()); !errors.Is(err, boom) {
		t.Fatalf("err = %v", err)
	}
}

func TestComposeVersionTrimsV(t *testing.T) {
	f := &fake{out: "v5.5.0\n"}
	got, err := Client{Exec: f.exec}.ComposeVersion(t.Context())
	if err != nil || got != "5.5.0" {
		t.Fatalf("got (%q, %v)", got, err)
	}
	if !slices.Equal(f.calls[0], []string{"compose", "version", "--short"}) {
		t.Fatalf("argv %v", f.calls[0])
	}
}

func TestImagePresentFalseOnNoSuchImage(t *testing.T) {
	c := Client{Exec: (&fake{err: errors.New("docker image: exit status 1: Error response from daemon: No such image: x:1")}).exec}
	ok, err := c.ImagePresent(t.Context(), "x:1")
	if err != nil || ok {
		t.Fatalf("got (%v, %v)", ok, err)
	}
	f := &fake{out: "sha256:abc\n"}
	ok, err = Client{Exec: f.exec}.ImagePresent(t.Context(), "x:1")
	if err != nil || !ok {
		t.Fatalf("got (%v, %v)", ok, err)
	}
	if !slices.Equal(f.calls[0], []string{"image", "inspect", "--format", "{{.Id}}", "x:1"}) {
		t.Fatalf("argv %v", f.calls[0])
	}
	other := errors.New("permission denied")
	if _, err := (Client{Exec: (&fake{err: other}).exec}).ImagePresent(t.Context(), "x:1"); !errors.Is(err, other) {
		t.Fatalf("err = %v", err)
	}
}

func TestMemInUseParsesUnitsAndExcludesPrefix(t *testing.T) {
	f := &fake{out: `{"Name":"other-a","MemUsage":"1.5GiB / 7.6GiB"}
{"Name":"other-b","MemUsage":"512MiB / 7.6GiB"}
{"Name":"other-c","MemUsage":"800KiB / 7.6GiB"}
{"Name":"other-d","MemUsage":"100B / 7.6GiB"}
{"Name":"failcraft-flashsale-pg-1","MemUsage":"3GiB / 7.6GiB"}
`}
	got, err := Client{Exec: f.exec}.MemInUse(t.Context(), "failcraft-flashsale-")
	if err != nil {
		t.Fatal(err)
	}
	want := int64(1.5*(1<<30)) + 512<<20 + 800<<10 + 100
	if got != want {
		t.Fatalf("got %d, want %d", got, want)
	}
	if !slices.Equal(f.calls[0], []string{"stats", "--no-stream", "--format", "{{json .}}"}) {
		t.Fatalf("argv %v", f.calls[0])
	}
}

func TestMemInUseRejectsUnknownUnit(t *testing.T) {
	f := &fake{out: `{"Name":"a","MemUsage":"1 parsec / 2 parsec"}`}
	if _, err := (Client{Exec: f.exec}).MemInUse(t.Context(), "x"); err == nil {
		t.Fatal("want error")
	}
}

func TestPlatform(t *testing.T) {
	for arch, want := range map[string]string{
		"aarch64": "linux/arm64", "arm64": "linux/arm64",
		"x86_64": "linux/amd64", "amd64": "linux/amd64",
		"riscv64": "linux/riscv64",
	} {
		if got := Platform(Info{Architecture: arch}); got != want {
			t.Errorf("%s: got %q, want %q", arch, got, want)
		}
	}
}

func TestExecUsesArgvNotShell(t *testing.T) {
	t.Setenv("PATH", t.TempDir()) // no docker here
	if _, err := SystemExec(t.Context(), nil, "info"); !errors.Is(err, ErrNoDocker) {
		t.Fatalf("err = %v", err)
	}
}

func TestComposePsParsesLinesAndArray(t *testing.T) {
	line1 := `{"Service":"pg","State":"running","Health":"healthy","Publishers":[{"URL":"127.0.0.1","TargetPort":5432,"PublishedPort":55001,"Protocol":"tcp"}]}`
	line2 := `{"Service":"lb","State":"running","Health":"","Publishers":null}`
	want := []Container{
		{Service: "pg", State: "running", Health: "healthy", Publishers: []Publisher{{URL: "127.0.0.1", TargetPort: 5432, PublishedPort: 55001, Protocol: "tcp"}}},
		{Service: "lb", State: "running"},
	}
	for name, out := range map[string]string{"lines": line1 + "\n" + line2 + "\n", "array": "[" + line1 + "," + line2 + "]"} {
		f := &fake{out: out}
		got, err := Client{Exec: f.exec}.ComposePs(t.Context(), "p")
		if err != nil || !reflect.DeepEqual(got, want) {
			t.Errorf("%s: got (%+v, %v)", name, got, err)
		}
		if !slices.Equal(f.calls[0], []string{"compose", "-p", "p", "ps", "-a", "--format", "json"}) {
			t.Errorf("%s: argv %v", name, f.calls[0])
		}
	}
	if got, err := (Client{Exec: (&fake{out: "\n"}).exec}).ComposePs(t.Context(), "p"); err != nil || len(got) != 0 {
		t.Errorf("empty: got (%+v, %v)", got, err)
	}
	if _, err := (Client{Exec: (&fake{out: "not json"}).exec}).ComposePs(t.Context(), "p"); err == nil {
		t.Error("garbage: want an error")
	}
}

func TestComposeDownVolumesFlag(t *testing.T) {
	for _, volumes := range []bool{false, true} {
		f := &fake{}
		if err := (Client{Exec: f.exec}).ComposeDown(t.Context(), "p", volumes); err != nil {
			t.Fatal(err)
		}
		want := []string{"compose", "-p", "p", "down", "--remove-orphans"}
		if volumes {
			want = append(want, "-v")
		}
		if !slices.Equal(f.calls[0], want) {
			t.Errorf("volumes=%v: argv %v, want %v", volumes, f.calls[0], want)
		}
	}
}

func TestComposeUpArgvAndProgress(t *testing.T) {
	var gotProgress io.Writer
	var gotArgs []string
	c := Client{Exec: func(_ context.Context, progress io.Writer, args ...string) ([]byte, error) {
		gotProgress, gotArgs = progress, args
		return nil, nil
	}}
	var buf bytes.Buffer
	if err := c.ComposeUp(t.Context(), "p", "/tmp/c.json", &buf); err != nil {
		t.Fatal(err)
	}
	want := []string{"compose", "-p", "p", "-f", "/tmp/c.json", "up", "-d", "--wait", "--wait-timeout", "300", "--remove-orphans"}
	if !slices.Equal(gotArgs, want) || gotProgress != io.Writer(&buf) {
		t.Fatalf("argv %v, progress %v", gotArgs, gotProgress)
	}
	if err := c.ComposeUp(t.Context(), "p", "/tmp/c.json", &buf, "pg"); err != nil {
		t.Fatal(err)
	}
	if !slices.Equal(gotArgs, append(want, "pg")) {
		t.Fatalf("with a service: argv %v", gotArgs)
	}
}

func TestImageRemoveArgv(t *testing.T) {
	f := &fake{}
	if err := (Client{Exec: f.exec}).ImageRemove(t.Context(), "x:1"); err != nil {
		t.Fatal(err)
	}
	if !slices.Equal(f.calls[0], []string{"image", "rm", "x:1"}) {
		t.Fatalf("argv %v", f.calls[0])
	}
}

func TestComposeFaultVerbs(t *testing.T) {
	f := &fake{}
	c := Client{Exec: f.exec}
	for _, err := range []error{
		c.ComposePause(t.Context(), "p", "pg"),
		c.ComposeUnpause(t.Context(), "p", "pg", "pay"),
		c.ComposeKill(t.Context(), "p", "pg"),
		c.ComposeStart(t.Context(), "p", "pg"),
	} {
		if err != nil {
			t.Fatal(err)
		}
	}
	want := [][]string{
		{"compose", "-p", "p", "pause", "pg"},
		{"compose", "-p", "p", "unpause", "pg", "pay"},
		{"compose", "-p", "p", "kill", "-s", "SIGKILL", "pg"},
		{"compose", "-p", "p", "start", "pg"},
	}
	if !reflect.DeepEqual(f.calls, want) {
		t.Fatalf("argv %v, want %v", f.calls, want)
	}
}

// Every Compose call runs in the stack directory with its Compose file, whatever the caller's working
// directory or COMPOSE_FILE say.
func TestComposePinsProjectDirectory(t *testing.T) {
	dir := t.TempDir()
	calls := func() [][]string {
		f := &fake{}
		c := Client{Exec: f.exec}.In(dir)
		_ = c.ComposeDown(t.Context(), "p", true)
		_, _ = c.ComposePs(t.Context(), "p")
		_ = c.ComposePause(t.Context(), "p", "pg")
		_ = c.ComposeUnpause(t.Context(), "p", "pg")
		_ = c.ComposeKill(t.Context(), "p", "pg")
		_ = c.ComposeStart(t.Context(), "p", "pg")
		_ = c.ComposeUp(t.Context(), "p", filepath.Join(dir, "compose.json"), nil)
		return f.calls
	}
	verbs := [][]string{
		{"down", "--remove-orphans", "-v"}, {"ps", "-a", "--format", "json"}, {"pause", "pg"}, {"unpause", "pg"},
		{"kill", "-s", "SIGKILL", "pg"}, {"start", "pg"},
	}
	up := []string{"up", "-d", "--wait", "--wait-timeout", "300", "--remove-orphans"}
	file := filepath.Join(dir, "compose.json")

	got := calls() // no compose.json yet: the directory alone
	for i, v := range verbs {
		want := append([]string{"compose", "--project-directory", dir, "-p", "p"}, v...)
		if !slices.Equal(got[i], want) {
			t.Errorf("without a file: argv %v, want %v", got[i], want)
		}
	}
	if want := append([]string{"compose", "--project-directory", dir, "-p", "p", "-f", file}, up...); !slices.Equal(got[6], want) {
		t.Errorf("up: argv %v, want %v", got[6], want)
	}

	if err := os.WriteFile(file, []byte("{}"), 0o600); err != nil {
		t.Fatal(err)
	}
	got = calls()
	for i, v := range verbs {
		want := append([]string{"compose", "--project-directory", dir, "-p", "p", "-f", file}, v...)
		if !slices.Equal(got[i], want) {
			t.Errorf("with a file: argv %v, want %v", got[i], want)
		}
	}
	if want := append([]string{"compose", "--project-directory", dir, "-p", "p", "-f", file}, up...); !slices.Equal(got[6], want) {
		t.Errorf("up with a file: argv %v (one -f), want %v", got[6], want)
	}
}

// SystemExec hands the docker child the environment minus Compose's overrides: a fake docker on PATH reports
// what it was given.
func TestSystemExecUsesChildEnv(t *testing.T) {
	bin := t.TempDir()
	script := "#!/bin/sh\nprintf 'COMPOSE_FILE=[%s] COMPOSE_PROJECT_NAME=[%s] COMPOSE_PROFILES=[%s] KEEP=[%s]' \"$COMPOSE_FILE\" \"$COMPOSE_PROJECT_NAME\" \"$COMPOSE_PROFILES\" \"$FC_KEEP\"\n"
	if err := os.WriteFile(filepath.Join(bin, "docker"), []byte(script), 0o700); err != nil { //nolint:gosec // a test executable
		t.Fatal(err)
	}
	t.Setenv("PATH", bin)
	t.Setenv("COMPOSE_FILE", "/x/compose.yaml")
	t.Setenv("COMPOSE_PROJECT_NAME", "x")
	t.Setenv("COMPOSE_PROFILES", "a")
	t.Setenv("FC_KEEP", "yes")
	out, err := SystemExec(t.Context(), nil, "info")
	if err != nil {
		t.Fatal(err)
	}
	if want := "COMPOSE_FILE=[] COMPOSE_PROJECT_NAME=[] COMPOSE_PROFILES=[] KEEP=[yes]"; string(out) != want {
		t.Fatalf("child saw %q, want %q", out, want)
	}
}

func TestChildEnvDropsComposeOverrides(t *testing.T) {
	got := childEnv([]string{"PATH=/bin", "COMPOSE_FILE=/x/compose.yaml", "COMPOSE_PROJECT_NAME=x", "COMPOSE_PROFILES=a",
		"DOCKER_HOST=unix:///s", "COMPOSE_FILEX=keep"})
	want := []string{"PATH=/bin", "DOCKER_HOST=unix:///s", "COMPOSE_FILEX=keep"}
	if !slices.Equal(got, want) {
		t.Fatalf("env %v, want %v", got, want)
	}
}

func TestImageSave(t *testing.T) {
	f := &fake{out: "tar-bytes"}
	got, err := Client{Exec: f.exec, Dir: "/stacks/flashsale"}.ImageSave(t.Context(), "failcraft-services:dev")
	if err != nil || string(got) != "tar-bytes" {
		t.Fatalf("got %q, %v", got, err)
	}
	if !slices.Equal(f.calls[0], []string{"image", "save", "failcraft-services:dev"}) {
		t.Fatalf("argv %v", f.calls[0])
	}
}

func TestInfoCgroupVersion(t *testing.T) {
	got, err := Client{Exec: (&fake{out: `{"CgroupVersion":"2"}`}).exec}.Info(t.Context())
	if err != nil || got.CgroupVersion != "2" {
		t.Fatalf("got %+v, %v", got, err)
	}
}
