// Command fakepay runs the fake payment provider; `fakepay health` is the container healthcheck.
package main

import (
	"context"
	"fmt"
	"os"
	"os/signal"
	"strconv"
	"syscall"

	"github.com/chinmay29hub/failcraft/services/internal/fakepay"
	"github.com/chinmay29hub/failcraft/services/internal/svc"
)

func main() {
	if len(os.Args) > 1 && os.Args[1] == "health" {
		os.Exit(svc.Healthcheck("http://127.0.0.1:8080/readyz"))
	}
	if err := run(); err != nil {
		fmt.Fprintln(os.Stderr, "fakepay:", err)
		os.Exit(1)
	}
}

func run() error {
	cfg, err := fakepay.ParseConfig([]byte(os.Getenv("FAILCRAFT_CONFIG")))
	if err != nil {
		return err
	}
	port := os.Getenv("PORT")
	if port == "" {
		port = "8080"
	}
	if n, err := strconv.Atoi(port); err != nil || n < 1 || n > 65535 {
		return fmt.Errorf("bad PORT %q", port)
	}
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()
	shutdown, err := svc.SetupOTel(ctx, "fakepay")
	if err != nil {
		return err
	}
	defer func() { _ = shutdown(context.WithoutCancel(ctx)) }() // flush after SIGTERM too
	return svc.Serve(ctx, ":"+port, svc.Traced(fakepay.New(cfg).Handler(), "fakepay"))
}
