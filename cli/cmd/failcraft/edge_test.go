package main

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"net"
	"os"
	"path/filepath"
	"runtime"
	"strconv"
	"strings"
	"testing"

	"github.com/chinmay29hub/failcraft/cli/internal/engine"
	realrun "github.com/chinmay29hub/failcraft/cli/internal/run"
	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

// A design argument that is not a usable design stops `up` before Docker is touched or anything is written, and the
// message names the problem.
func TestUpRefusesUnusableDesignArguments(t *testing.T) {
	dir := t.TempDir()
	file := func(name, body string) string {
		p := filepath.Join(dir, name)
		if err := os.WriteFile(p, []byte(body), 0o600); err != nil {
			t.Fatal(err)
		}
		return p
	}
	cases := []struct{ name, arg, want string }{
		{"missing file", filepath.Join(dir, "nope.json"), "does not exist"},
		{"missing relative path", "designs/nope.json", `design file "designs/nope.json" does not exist`},
		{"unknown preset", "99", `unknown design "99"`},
		{"a directory", dir, "is not a regular file"},
		{"malformed JSON", file("bad.json", "{"), "is not valid JSON"},
		{"empty file", file("empty.json", ""), "is not valid JSON"},
		{"a JSON array", file("arr.json", "[]"), "design:"},
		{"JSON null", file("null.json", "null"), "invalid type: null"},
		{"huge JSON", file("huge.json", `{"a":"`+strings.Repeat("x", 2<<20)+`"}`), "is larger than 1 MiB"},
		{"deeply nested JSON", file("deep.json", strings.Repeat("[", 200000)+strings.Repeat("]", 200000)), "is not valid JSON"},
		{"unknown field", file("field.json", `{"boxes":[{"id":"pg","kind":"postgres","tech":"nope"}],"links":[]}`), "unknown field `tech`"},
		{"unsupported kind", file("kind.json", `{"boxes":[{"id":"cache","kind":"valkey"}],"links":[]}`), "box cache: kind valkey"},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			e := newLifeEnv(t)
			if code := run([]string{"up", "flashsale", "--yes", "--design", c.arg}, e.a); code != 1 {
				t.Fatalf("exit %d, stderr %s", code, e.errOut)
			}
			if !strings.Contains(e.errOut.String(), c.want) {
				t.Errorf("stderr lacks %q:\n%.400s", c.want, e.errOut)
			}
			if len(e.docker.calls) != 0 {
				t.Errorf("docker was called: %v", e.docker.calls)
			}
			if _, err := os.Stat(filepath.Join(e.home, "stacks")); !os.IsNotExist(err) {
				t.Errorf("something was written: %v", err)
			}
		})
	}
}

func TestRunRefusesBadScenarioAndFlags(t *testing.T) {
	e := newLifeEnv(t)
	for args, want := range map[string]string{
		"--scenario ./nope.json":   `scenario file "./nope.json" does not exist`,
		"--scenario nope":          `unknown scenario "nope"`,
		"--duration-ms 0":          "invalid --duration-ms 0",
		"--max-lag -1s":            "invalid --max-lag",
		"--seed 12345678901234567": "invalid --seed",
		"--seed ''":                "invalid --seed",
	} {
		e.errOut.Reset()
		argv := append([]string{"run"}, strings.Fields(strings.ReplaceAll(args, "''", "x!"))...)
		wantCode := 2 // a bad flag
		if strings.HasPrefix(args, "--scenario") {
			wantCode = 1
		}
		if code := run(argv, e.a); code != wantCode || !strings.Contains(e.errOut.String(), want) {
			t.Errorf("%s: exit %d, stderr %.300s, want %q", args, code, e.errOut, want)
		}
	}
	if len(e.docker.calls) != 0 {
		t.Errorf("docker was called: %v", e.docker.calls)
	}
}

func TestUIPortOutOfRangeIsRefusedBeforeStartingAnything(t *testing.T) {
	for _, port := range []string{"99999", "-1"} {
		e := newLifeEnv(t)
		for _, argv := range [][]string{{"up", "flashsale", "--yes", "--no-ui", "--ui-port", port}, {"ui", "--ui-port", port}} {
			e.errOut.Reset()
			if code := run(argv, e.a); code != 2 || !strings.Contains(e.errOut.String(), "invalid --ui-port "+port) {
				t.Errorf("%v: exit %d, stderr %s", argv, code, e.errOut)
			}
		}
		if len(e.docker.calls) != 0 {
			t.Errorf("port %s: docker was called: %v", port, e.docker.calls)
		}
	}
}

func TestDownRefusesAnUnknownSim(t *testing.T) {
	e := newLifeEnv(t)
	if code := run([]string{"down", "nosuchsim"}, e.a); code != 1 || !strings.Contains(e.errOut.String(), `unknown sim "nosuchsim"`) {
		t.Fatalf("exit %d, stderr %s", code, e.errOut)
	}
	if len(e.docker.calls) != 0 {
		t.Errorf("docker was called: %v", e.docker.calls)
	}
}

// With no stack up, `down` succeeds (twice) and says so.
func TestDownTwiceWithNothingUp(t *testing.T) {
	e := newLifeEnv(t)
	e.docker.ps = ""
	for range 2 {
		if code := run([]string{"down", "--purge", "--yes"}, e.a); code != 0 {
			t.Fatalf("exit %d, stderr %s", code, e.errOut)
		}
	}
}

func TestUpWithDockerNotRunningRefusesAndWritesNothingToDocker(t *testing.T) {
	e := newLifeEnv(t)
	e.docker.info = "" // replaced below by a failing exec
	e.a.docker.Exec = func(_ context.Context, _ io.Writer, args ...string) ([]byte, error) {
		e.docker.mu.Lock()
		e.docker.calls = append(e.docker.calls, args)
		e.docker.mu.Unlock()
		return nil, errors.New("Cannot connect to the Docker daemon at unix:///var/run/docker.sock. Is the docker daemon running?")
	}
	code := run([]string{"up", "flashsale", "--yes", "--no-ui"}, e.a)
	if code == 0 {
		t.Fatal("up succeeded without a Docker daemon")
	}
	out := e.out.String() + e.errOut.String()
	if !strings.Contains(strings.ToLower(out), "docker") {
		t.Errorf("no message about Docker:\n%s", out)
	}
	if n := len(e.docker.composeCalls()); n != 0 {
		t.Errorf("compose changed the stack %d times", n)
	}
}

func TestExportToAnUnwritablePathFailsClearly(t *testing.T) {
	if runtime.GOOS == "windows" || os.Geteuid() == 0 {
		t.Skip("permissions are not enforced")
	}
	e := newLifeEnv(t)
	rf := engine.RunFile{SchemaVersion: 1, Mode: "real", Request: engine.RunRequest{Seed: "000000000000002a"},
		Summary: engine.RunSummary{SimSummary: json.RawMessage(`{"checks":[]}`)}}
	if _, err := realrun.Save(e.home, rf, nil, "01-naive-rmw"); err != nil {
		t.Fatal(err)
	}
	ro := filepath.Join(t.TempDir(), "ro")
	if err := os.Mkdir(ro, 0o500); err != nil {
		t.Fatal(err)
	}
	for _, out := range []string{filepath.Join(ro, "r.gz"), filepath.Join(ro, "missing", "r.gz")} {
		e.errOut.Reset()
		if code := run([]string{"export", "latest", "-o", out}, e.a); code != 1 || !strings.Contains(e.errOut.String(), "r.gz") {
			t.Errorf("%s: exit %d, stderr %q", out, code, e.errOut)
		}
	}
}

func TestExportRefusesToOverwriteUnlessForced(t *testing.T) {
	e := newLifeEnv(t)
	rf := engine.RunFile{SchemaVersion: 1, Mode: "real", Request: engine.RunRequest{Seed: "000000000000002a"},
		Summary: engine.RunSummary{SimSummary: json.RawMessage(`{"checks":[]}`)}}
	if _, err := realrun.Save(e.home, rf, nil, "01-naive-rmw"); err != nil {
		t.Fatal(err)
	}
	dir := t.TempDir()
	out := filepath.Join(dir, "r.gz")
	if err := os.WriteFile(out, []byte("keep"), 0o600); err != nil {
		t.Fatal(err)
	}
	targets := []string{out}
	link := filepath.Join(dir, "link.gz")
	if err := os.Symlink(out, link); err == nil {
		targets = append(targets, link)
	} else if runtime.GOOS != "windows" { // Windows needs a privilege for symlinks
		t.Fatal(err)
	}
	for _, target := range targets {
		e.errOut.Reset()
		if code := run([]string{"export", "latest", "-o", target}, e.a); code != 1 || !strings.Contains(e.errOut.String(), "--force") {
			t.Errorf("%s: exit %d, stderr %q", target, code, e.errOut)
		}
	}
	if b, _ := os.ReadFile(out); string(b) != "keep" {
		t.Errorf("the existing file was overwritten: %q", b)
	}
	if len(targets) == 2 { // --force replaces the link itself and leaves the file it points to alone
		if code := run([]string{"export", "latest", "-o", link, "--force"}, e.a); code != 0 {
			t.Errorf("--force on a link: exit %d, stderr %q", code, e.errOut)
		}
		if b, _ := os.ReadFile(out); string(b) != "keep" {
			t.Errorf("--force wrote through the link: %q", b)
		}
		if fi, err := os.Lstat(link); err != nil || fi.Mode()&os.ModeSymlink != 0 {
			t.Errorf("the link was not replaced by a file: %v, %v", fi, err)
		}
	}
	if code := run([]string{"export", "latest", "-o", out, "--force"}, e.a); code != 0 {
		t.Errorf("--force: exit %d, stderr %q", code, e.errOut)
	}
	if b, _ := os.ReadFile(out); len(b) < 2 || b[0] != 0x1f || b[1] != 0x8b {
		t.Errorf("--force did not write the gzip export: %q", b)
	}
	e.errOut.Reset()
	if code := run([]string{"export", "latest", "-o", dir, "--force"}, e.a); code != 2 || !strings.Contains(e.errOut.String(), "is a directory") {
		t.Errorf("directory: exit %d, stderr %q", code, e.errOut)
	}
	if dirLink := filepath.Join(t.TempDir(), "dirlink"); os.Symlink(dir, dirLink) == nil { // --force replaces a link to a directory too
		if code := run([]string{"export", "latest", "-o", dirLink, "--force"}, e.a); code != 0 {
			t.Errorf("--force on a link to a directory: exit %d, stderr %q", code, e.errOut)
		}
		if fi, err := os.Stat(dir); err != nil || !fi.IsDir() {
			t.Errorf("the directory behind the link changed: %v, %v", fi, err)
		}
	}
	if runtime.GOOS != "windows" { // a device or pipe is streamed into, and the path is not printed into the stream
		e.out.Reset()
		if code := run([]string{"export", "latest", "-o", os.DevNull}, e.a); code != 0 || e.out.Len() != 0 {
			t.Errorf("%s: exit %d, stdout %q, stderr %q", os.DevNull, code, e.out, e.errOut)
		}
	}
}

// The UI's port is taken: the error says which port, and the stack stays up for another try.
func TestUIPortInUseNamesThePort(t *testing.T) {
	e := newLifeEnv(t)
	if err := stack.SaveState(e.home, stack.State{Sim: "flashsale", Project: "failcraft-flashsale"}); err != nil {
		t.Fatal(err)
	}
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = ln.Close() }()
	port := strconv.Itoa(ln.Addr().(*net.TCPAddr).Port)
	code := run([]string{"ui", "--no-open", "--dev-ui", "http://127.0.0.1:1", "--ui-port", port}, e.a)
	if code != 1 || !strings.Contains(e.errOut.String(), port) {
		t.Fatalf("exit %d, stderr %q, want the port %s named", code, e.errOut, port)
	}
}

var _ = errors.New
