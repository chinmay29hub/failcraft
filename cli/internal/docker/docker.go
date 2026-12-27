// Package docker asks the local Docker CLI for the facts the pre-flight check needs.
package docker

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
)

// Exec runs `docker <args>` and returns stdout. A non-nil progress receives stderr as it arrives.
type Exec func(ctx context.Context, progress io.Writer, args ...string) (stdout []byte, err error)

// ErrNoDocker means the docker CLI is not installed.
var ErrNoDocker = errors.New("docker CLI not found")

// SystemExec runs the docker CLI with an argv list, never through a shell. The error carries stderr.
func SystemExec(ctx context.Context, progress io.Writer, args ...string) ([]byte, error) {
	cmd := exec.CommandContext(ctx, "docker", args...) //nolint:gosec // fixed binary, argv only
	var stdout, stderr bytes.Buffer
	cmd.Env = childEnv(os.Environ())
	cmd.Stdout = &stdout
	cmd.Stderr = &stderr
	if progress != nil {
		cmd.Stderr = io.MultiWriter(&stderr, progress)
	}
	if err := cmd.Run(); err != nil {
		if errors.Is(err, exec.ErrNotFound) {
			return nil, ErrNoDocker
		}
		return nil, fmt.Errorf("docker %s: %w: %s", args[0], err, strings.TrimSpace(stderr.String()))
	}
	return stdout.Bytes(), nil
}

// childEnv is env without the variables that would point Compose at another file, project or profile.
func childEnv(env []string) []string {
	out := make([]string, 0, len(env))
	for _, kv := range env {
		switch k, _, _ := strings.Cut(kv, "="); k {
		case "COMPOSE_FILE", "COMPOSE_PROJECT_NAME", "COMPOSE_PROFILES":
		default:
			out = append(out, kv)
		}
	}
	return out
}

// Client wraps an Exec; tests inject a fake. Dir is the stack directory (stacks/<sim>): every Compose call
// runs with --project-directory Dir and, when it exists, -f Dir/compose.json, so neither the caller's working
// directory nor a compose.yaml found there is ever used. An empty Dir adds neither (unit tests).
type Client struct {
	Exec Exec
	Dir  string
}

// In returns the client pinned to a stack directory.
func (c Client) In(dir string) Client {
	c.Dir = dir
	return c
}

// composeArgs is "compose [--project-directory Dir] -p project [-f file] args...". An empty file means
// Dir/compose.json when it exists.
func (c Client) composeArgs(project, file string, args ...string) []string {
	out := []string{"compose"}
	if c.Dir != "" {
		out = append(out, "--project-directory", c.Dir)
		if f := filepath.Join(c.Dir, "compose.json"); file == "" {
			if _, err := os.Stat(f); err == nil {
				file = f
			}
		}
	}
	out = append(out, "-p", project)
	if file != "" {
		out = append(out, "-f", file)
	}
	return append(out, args...)
}

// Info is the part of `docker info` we use (field names as in its JSON).
type Info struct {
	ServerVersion   string
	NCPU            int
	MemTotal        int64
	Architecture    string
	OperatingSystem string
	OSType          string
	CgroupVersion   string
}

func (c Client) Info(ctx context.Context) (Info, error) {
	out, err := c.Exec(ctx, nil, "info", "--format", "{{json .}}")
	if err != nil {
		return Info{}, err
	}
	var i Info
	if err := json.Unmarshal(out, &i); err != nil {
		return Info{}, fmt.Errorf("docker info: %w", err)
	}
	return i, nil
}

// ComposeVersion returns the Compose plugin version without a leading "v".
func (c Client) ComposeVersion(ctx context.Context) (string, error) {
	out, err := c.Exec(ctx, nil, "compose", "version", "--short")
	if err != nil {
		return "", err
	}
	return strings.TrimPrefix(strings.TrimSpace(string(out)), "v"), nil
}

// ImagePresent reports whether the image is in the local store.
func (c Client) ImagePresent(ctx context.Context, ref string) (bool, error) {
	_, err := c.Exec(ctx, nil, "image", "inspect", "--format", "{{.Id}}", ref)
	if err == nil {
		return true, nil
	}
	if strings.Contains(strings.ToLower(err.Error()), "no such image") {
		return false, nil
	}
	return false, err
}

var memUnits = map[string]float64{"B": 1, "KiB": 1 << 10, "MiB": 1 << 20, "GiB": 1 << 30, "TiB": 1 << 40}

// MemInUse sums the memory of running containers whose name does not start with excludePrefix.
func (c Client) MemInUse(ctx context.Context, excludePrefix string) (int64, error) {
	out, err := c.Exec(ctx, nil, "stats", "--no-stream", "--format", "{{json .}}")
	if err != nil {
		return 0, err
	}
	var total int64
	for line := range strings.SplitSeq(string(out), "\n") {
		if strings.TrimSpace(line) == "" {
			continue
		}
		var s struct{ Name, MemUsage string }
		if err := json.Unmarshal([]byte(line), &s); err != nil {
			return 0, fmt.Errorf("docker stats: %w", err)
		}
		if strings.HasPrefix(s.Name, excludePrefix) {
			continue
		}
		n, err := parseMem(s.MemUsage)
		if err != nil {
			return 0, err
		}
		total += n
	}
	return total, nil
}

// parseMem reads the used part of "1.5GiB / 7.6GiB".
func parseMem(usage string) (int64, error) {
	used, _, _ := strings.Cut(usage, "/")
	used = strings.TrimSpace(used)
	i := strings.IndexFunc(used, func(r rune) bool { return r != '.' && (r < '0' || r > '9') })
	if i <= 0 {
		return 0, fmt.Errorf("docker stats: cannot read memory %q", usage)
	}
	v, err := strconv.ParseFloat(used[:i], 64)
	mult, ok := memUnits[used[i:]]
	if err != nil || !ok {
		return 0, fmt.Errorf("docker stats: cannot read memory %q", usage)
	}
	return int64(v * mult), nil
}

// Platform maps the daemon's architecture to an image platform such as "linux/arm64".
func Platform(i Info) string {
	switch i.Architecture {
	case "aarch64", "arm64":
		return "linux/arm64"
	case "x86_64", "amd64":
		return "linux/amd64"
	}
	return "linux/" + i.Architecture
}

// Publisher is one published port of a container, as `docker compose ps --format json` reports it.
type Publisher struct {
	URL           string
	TargetPort    int
	PublishedPort int
	Protocol      string
}

// Container is the part of a Compose container we use.
type Container struct {
	Service, State, Health string
	Publishers             []Publisher
}

// ComposeUp starts the project's containers (only the named services, and what they depend on, when any are
// given) and waits up to 5 minutes until they are running and healthy. progress receives Compose's own output.
func (c Client) ComposeUp(ctx context.Context, project, file string, progress io.Writer, services ...string) error {
	args := c.composeArgs(project, file, "up", "-d", "--wait", "--wait-timeout", "300", "--remove-orphans")
	_, err := c.Exec(ctx, progress, append(args, services...)...)
	return err
}

// ComposeDown stops and removes the project's containers; volumes also removes its data volumes.
// It finds the containers by project label, so it works without a Compose file.
func (c Client) ComposeDown(ctx context.Context, project string, volumes bool) error {
	args := c.composeArgs(project, "", "down", "--remove-orphans")
	if volumes {
		args = append(args, "-v")
	}
	_, err := c.Exec(ctx, nil, args...)
	return err
}

// ComposePs lists the project's containers, stopped ones included. Compose prints JSON lines
// (v2.21+) or, before that, one array; both are accepted.
func (c Client) ComposePs(ctx context.Context, project string) ([]Container, error) {
	out, err := c.Exec(ctx, nil, c.composeArgs(project, "", "ps", "-a", "--format", "json")...)
	if err != nil {
		return nil, err
	}
	out = bytes.TrimSpace(out)
	if len(out) == 0 {
		return nil, nil
	}
	var cs []Container
	if out[0] == '[' {
		if err := json.Unmarshal(out, &cs); err != nil {
			return nil, fmt.Errorf("docker compose ps: %w", err)
		}
		return cs, nil
	}
	dec := json.NewDecoder(bytes.NewReader(out))
	for dec.More() {
		var ct Container
		if err := dec.Decode(&ct); err != nil {
			return nil, fmt.Errorf("docker compose ps: %w", err)
		}
		cs = append(cs, ct)
	}
	return cs, nil
}

// ImageSave returns the image as a `docker save` tar archive.
func (c Client) ImageSave(ctx context.Context, ref string) ([]byte, error) {
	return c.Exec(ctx, nil, "image", "save", ref)
}

// ImageRemove removes an image from the local store.
func (c Client) ImageRemove(ctx context.Context, ref string) error {
	_, err := c.Exec(ctx, nil, "image", "rm", ref)
	return err
}

func (c Client) compose(ctx context.Context, project, verb string, args ...string) error {
	_, err := c.Exec(ctx, nil, c.composeArgs(project, "", append([]string{verb}, args...)...)...)
	return err
}

// ComposePause freezes the named services' containers (their processes stop; connections stay open).
func (c Client) ComposePause(ctx context.Context, project string, services ...string) error {
	return c.compose(ctx, project, "pause", services...)
}

// ComposeUnpause thaws the named services' containers.
func (c Client) ComposeUnpause(ctx context.Context, project string, services ...string) error {
	return c.compose(ctx, project, "unpause", services...)
}

// ComposeKill sends SIGKILL to the named services' containers.
func (c Client) ComposeKill(ctx context.Context, project string, services ...string) error {
	return c.compose(ctx, project, "kill", append([]string{"-s", "SIGKILL"}, services...)...)
}

// ComposeRemove stops and removes the named services' containers and their anonymous volumes; ComposeUp makes a fresh one.
func (c Client) ComposeRemove(ctx context.Context, project string, services ...string) error {
	return c.compose(ctx, project, "rm", append([]string{"-f", "-s", "-v"}, services...)...)
}

// ComposeStart starts the named services' existing containers again.
func (c Client) ComposeStart(ctx context.Context, project string, services ...string) error {
	return c.compose(ctx, project, "start", services...)
}
