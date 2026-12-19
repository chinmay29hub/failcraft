package svc

import (
	"context"
	"fmt"
	"net/http"
	"os"
	"os/signal"
	"strconv"
	"syscall"
)

// Build configures a service and returns its handler and optional cleanup.
type Build func(ctx context.Context, cfg []byte, getenv func(string) string) (http.Handler, func(), error)

// Main runs a service until shutdown or exits with status 1 on failure.
func Main(name string, build Build) {
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()
	if err := Run(ctx, name, os.Args, os.Getenv, build); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}

// Run handles container readiness checks and manages the service lifetime.
func Run(ctx context.Context, name string, args []string, getenv func(string) string, build Build) error {
	port := getenv("PORT")
	if port == "" {
		port = "8080"
	}
	if n, err := strconv.Atoi(port); err != nil || n < 1 || n > 65535 {
		return fmt.Errorf("%s: bad PORT %q", name, port)
	}
	if len(args) > 1 && args[1] == "health" {
		if Healthcheck("http://127.0.0.1:"+port+"/readyz") != 0 {
			return fmt.Errorf("%s: readiness check failed", name)
		}
		return nil
	}

	shutdown, err := SetupOTel(ctx, name)
	if err != nil {
		return fmt.Errorf("%s: %w", name, err)
	}
	defer func() { _ = shutdown(context.WithoutCancel(ctx)) }()

	handler, stop, err := build(ctx, []byte(getenv("FAILCRAFT_CONFIG")), getenv)
	if err != nil {
		return fmt.Errorf("%s: %w", name, err)
	}
	if stop != nil {
		defer stop()
	}
	if err := Serve(ctx, ":"+port, Traced(handler, name)); err != nil {
		return fmt.Errorf("%s: %w", name, err)
	}
	return nil
}
