package svc

import (
	"context"
	"errors"
	"net"
	"net/http"
	"net/http/httptest"
	"net/url"
	"strconv"
	"testing"
	"time"
)

func TestRunServesUntilCancel(t *testing.T) {
	ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
	defer cancel()
	var listen net.ListenConfig
	listener, err := listen.Listen(ctx, "tcp", ":0")
	if err != nil {
		t.Fatal(err)
	}
	port := strconv.Itoa(listener.Addr().(*net.TCPAddr).Port)
	if err := listener.Close(); err != nil {
		t.Fatal(err)
	}

	cleanups := 0
	build := func(context.Context, []byte, func(string) string) (http.Handler, func(), error) {
		mux := http.NewServeMux()
		mux.HandleFunc("GET /x", func(w http.ResponseWriter, _ *http.Request) {
			w.WriteHeader(http.StatusNoContent)
		})
		return mux, func() { cleanups++ }, nil
	}
	getenv := func(key string) string {
		if key == "PORT" {
			return port
		}
		return ""
	}
	runErr := make(chan error, 1)
	go func() { runErr <- Run(ctx, "test", nil, getenv, build) }()

	req, err := http.NewRequestWithContext(ctx, http.MethodGet, "http://127.0.0.1:"+port+"/x", nil)
	if err != nil {
		t.Fatal(err)
	}
	for {
		select {
		case err := <-runErr:
			t.Fatalf("server stopped before accepting requests: %v", err)
		case <-ctx.Done():
			t.Fatalf("server did not start: %v", ctx.Err())
		case <-time.After(10 * time.Millisecond):
		}
		resp, err := http.DefaultClient.Do(req)
		if err == nil {
			_ = resp.Body.Close()
			if resp.StatusCode != http.StatusNoContent {
				t.Fatalf("GET /x = %d", resp.StatusCode)
			}
			break
		}
	}
	cancel()
	if err := <-runErr; err != nil {
		t.Fatal(err)
	}
	if cleanups != 1 {
		t.Fatalf("service cleanup ran %d times", cleanups)
	}
}

func TestRunValidatesPortBeforeBuild(t *testing.T) {
	for _, port := range []string{"0", "70000", "abc"} {
		t.Run(port, func(t *testing.T) {
			getenv := func(string) string { return port }
			if err := Run(t.Context(), "test", nil, getenv, nil); err == nil {
				t.Fatal("expected invalid port error")
			}
		})
	}
}

func TestRunPassesConfigAndBuildError(t *testing.T) {
	buildErr := errors.New("invalid config")
	env := map[string]string{"FAILCRAFT_CONFIG": `{"test":true}`, "FAILCRAFT_DSN": "test-dsn"}
	getenv := func(key string) string { return env[key] }
	build := func(_ context.Context, cfg []byte, env func(string) string) (http.Handler, func(), error) {
		if string(cfg) != `{"test":true}` || env("FAILCRAFT_DSN") != "test-dsn" {
			t.Fatal("missing service configuration")
		}
		return nil, nil, buildErr
	}
	if err := Run(t.Context(), "test", nil, getenv, build); !errors.Is(err, buildErr) {
		t.Fatalf("expected build error, got %v", err)
	}
}

func TestRunHealthChecksReadiness(t *testing.T) {
	mux := http.NewServeMux()
	mux.HandleFunc("GET /readyz", func(w http.ResponseWriter, _ *http.Request) {
		w.WriteHeader(http.StatusOK)
	})
	server := httptest.NewServer(mux)
	t.Cleanup(server.Close)
	addr, err := url.Parse(server.URL)
	if err != nil {
		t.Fatal(err)
	}
	getenv := func(string) string { return addr.Port() }
	if err := Run(t.Context(), "test", []string{"test", "health"}, getenv, nil); err != nil {
		t.Fatal(err)
	}
}
