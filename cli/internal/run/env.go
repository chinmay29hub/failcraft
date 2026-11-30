package run

import (
	"context"
	"runtime"
	"strings"

	"github.com/chinmay29hub/failcraft/cli/internal/docker"
	"github.com/chinmay29hub/failcraft/cli/internal/engine"
	"github.com/chinmay29hub/failcraft/cli/internal/images"
	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

// CaptureEnvironment describes what a run runs on (the run file's `environment`): the machine, Docker and the
// image of every service of the stack (an own instance has no postgres service). ownPostgres is the own
// instance's server version, or "".
func CaptureEnvironment(ctx context.Context, dc docker.Client, svcs []stack.Service, cliVersion, ownPostgres string) (engine.Environment, error) {
	info, err := dc.Info(ctx)
	if err != nil {
		return engine.Environment{}, err
	}
	compose, err := dc.ComposeVersion(ctx)
	if err != nil {
		return engine.Environment{}, err
	}
	table, err := images.Load()
	if err != nil {
		return engine.Environment{}, err
	}
	imgs := map[string]string{}
	for _, s := range svcs {
		for name := range table {
			if ref, _, err := table.Resolve(name); err == nil && ref == s.Image {
				imgs[name] = ref
			}
		}
	}
	return engine.Environment{
		Target: "docker", CLIVersion: cliVersion, DockerVersion: info.ServerVersion, ComposeVersion: compose,
		DockerOS: info.OSType, DockerArch: strings.TrimPrefix(docker.Platform(info), "linux/"),
		DockerCPUs: uint32(max(info.NCPU, 0)), DockerMemBytes: uint64(max(info.MemTotal, 0)), //nolint:gosec // clamped at 0
		HostOS: runtime.GOOS, HostArch: runtime.GOARCH, Images: imgs, OwnPostgres: ownPostgres,
	}, nil
}
