// Command checkout runs one checkout replica; `checkout health` is the container healthcheck.
package main

import (
	"context"
	"errors"
	"fmt"
	"os"
	"os/signal"
	"strconv"
	"syscall"

	"github.com/chinmay29hub/failcraft/services/internal/checkout"
	"github.com/chinmay29hub/failcraft/services/internal/svc"
)

func main() {
	port, err := portEnv()
	if err == nil && len(os.Args) > 1 && os.Args[1] == "health" {
		os.Exit(svc.Healthcheck("http://127.0.0.1:" + port + "/readyz"))
	}
	if err == nil {
		err = run(port)
	}
	if err != nil {
		fmt.Fprintln(os.Stderr, "checkout:", err)
		os.Exit(1)
	}
}

func portEnv() (string, error) {
	port := os.Getenv("PORT")
	if port == "" {
		return "8080", nil
	}
	if n, err := strconv.Atoi(port); err != nil || n < 1 || n > 65535 {
		return "", fmt.Errorf("bad PORT %q", port)
	}
	return port, nil
}

func run(port string) error {
	cfg, err := checkout.LoadConfig([]byte(os.Getenv("FAILCRAFT_CONFIG")))
	if err != nil {
		return err
	}
	cfg.PodName = os.Getenv("FAILCRAFT_POD_NAME")
	cfg.GateKey = os.Getenv("FAILCRAFT_GATE_KEY")
	if cfg.Release, err = checkout.ParseRelease(os.Getenv("FAILCRAFT_RELEASE_BOX"), os.Getenv("FAILCRAFT_BAD_RELEASE")); err != nil {
		return err
	}
	dsn := os.Getenv("FAILCRAFT_DSN") // kept out of the config so the fixture holds no secret
	if dsn == "" {
		return errors.New("FAILCRAFT_DSN is required")
	}
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()
	shutdown, err := svc.SetupOTel(ctx, "checkout")
	if err != nil {
		return err
	}
	defer func() { _ = shutdown(context.WithoutCancel(ctx)) }() // flush after SIGTERM too
	s, err := checkout.NewServerWithEndpoints(ctx, cfg, dsn, checkout.StockEndpoints{
		ValkeyAddr:     os.Getenv("FAILCRAFT_VALKEY"),
		ValkeyPassword: os.Getenv("FAILCRAFT_VALKEY_PASSWORD"),
		AMQPURL:        os.Getenv("FAILCRAFT_AMQP"),
		MemcachedAddr:  os.Getenv("FAILCRAFT_MEMCACHED"),
		DynamoEndpoint: os.Getenv("FAILCRAFT_DYNAMODB"),
	})
	if err != nil {
		return err
	}
	defer s.Close()
	return svc.Serve(ctx, ":"+port, svc.Traced(s.Handler(), "checkout"))
}
