//go:build unix

package main

import (
	"context"
	"io"
	"os"
	"slices"
	"strings"
	"syscall"
	"testing"

	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

// Unix only: Windows has no syscall.Kill to send the process a Ctrl-C.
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
