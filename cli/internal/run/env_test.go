package run

import (
	"context"
	"io"
	"runtime"
	"testing"

	"github.com/chinmay29hub/failcraft/cli/internal/docker"
	"github.com/chinmay29hub/failcraft/cli/internal/images"
	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

func TestCaptureEnvironment(t *testing.T) {
	exec := func(_ context.Context, _ io.Writer, args ...string) ([]byte, error) {
		if args[0] == "compose" {
			return []byte("v5.5.0\n"), nil
		}
		return []byte(`{"ServerVersion":"29.8.2","NCPU":10,"MemTotal":8000,"Architecture":"aarch64","OSType":"linux"}`), nil
	}
	table, err := images.Load()
	if err != nil {
		t.Fatal(err)
	}
	proxy, _, _ := table.Resolve("toxiproxy")
	web, _, _ := table.Resolve("nginx")
	svcs := []stack.Service{{Name: "proxy", Image: proxy}, {Name: "lb", Image: web}}

	got, err := CaptureEnvironment(t.Context(), docker.Client{Exec: exec}, svcs, "1.2.3", "16.4")
	if err != nil {
		t.Fatal(err)
	}
	if got.Target != "docker" || got.CLIVersion != "1.2.3" || got.OwnPostgres != "16.4" {
		t.Errorf("target/cli/own = %q %q %q", got.Target, got.CLIVersion, got.OwnPostgres)
	}
	if got.DockerVersion != "29.8.2" || got.ComposeVersion != "5.5.0" || got.DockerOS != "linux" || got.DockerArch != "arm64" ||
		got.DockerCPUs != 10 || got.DockerMemBytes != 8000 || got.HostOS != runtime.GOOS || got.HostArch != runtime.GOARCH {
		t.Errorf("environment = %+v", got)
	}
	if len(got.Images) != 2 || got.Images["toxiproxy"] != proxy || got.Images["nginx"] != web {
		t.Errorf("images = %v, want only the services' images", got.Images)
	}
}
