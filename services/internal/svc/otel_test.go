package svc

import (
	"context"
	"net/http"
	"net/http/httptest"
	"sync/atomic"
	"testing"
)

func TestOTelNoopWithoutEndpoint(t *testing.T) {
	t.Setenv("OTEL_EXPORTER_OTLP_ENDPOINT", "")
	shutdown, err := SetupOTel(context.Background(), "checkout")
	if err != nil {
		t.Fatal(err)
	}
	if err := shutdown(context.Background()); err != nil {
		t.Fatal(err)
	}
}

func TestOTelExportsSpans(t *testing.T) {
	var traces atomic.Int32
	recv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Method == http.MethodPost && r.URL.Path == "/v1/traces" {
			traces.Add(1)
		}
	}))
	defer recv.Close()
	t.Setenv("OTEL_EXPORTER_OTLP_ENDPOINT", recv.URL)
	shutdown, err := SetupOTel(context.Background(), "checkout")
	if err != nil {
		t.Fatal(err)
	}
	app := httptest.NewServer(Traced(http.HandlerFunc(func(http.ResponseWriter, *http.Request) {}), "test"))
	defer app.Close()
	req, _ := http.NewRequestWithContext(context.Background(), http.MethodGet, app.URL, nil)
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	_ = resp.Body.Close()
	if err := shutdown(context.Background()); err != nil { // flushes the batcher
		t.Fatal(err)
	}
	if traces.Load() < 1 {
		t.Fatal("receiver got no POST /v1/traces")
	}
}
