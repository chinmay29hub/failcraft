package run

import (
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync/atomic"
	"testing"
	"time"
)

func TestSettleWaitsForAsyncWork(t *testing.T) {
	var polls atomic.Int32
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != "/admin/state" {
			t.Errorf("unexpected path %q", r.URL.Path)
		}
		pending := 0
		if polls.Add(1) == 1 {
			pending = 3
		}
		_ = json.NewEncoder(w).Encode(map[string]int{"pending": pending})
	}))
	t.Cleanup(server.Close)
	deps := Deps{HTTP: server.Client(), Endpoints: Endpoints{Jobs: []JobEndpoint{{Name: "worker", URL: server.URL}}}}
	if err := deps.waitForJobs(t.Context(), time.Second); err != nil {
		t.Fatal(err)
	}
	if count := polls.Load(); count != 3 {
		t.Fatalf("polled %d times, want one busy and two quiet samples", count)
	}
}

func TestSettleNamesUnfinishedJob(t *testing.T) {
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		_ = json.NewEncoder(w).Encode(map[string]int{"pending": 7})
	}))
	t.Cleanup(server.Close)
	deps := Deps{HTTP: server.Client(), Endpoints: Endpoints{Jobs: []JobEndpoint{{Name: "relay", URL: server.URL}}}}
	err := deps.waitForJobs(t.Context(), 120*time.Millisecond)
	if err == nil || !strings.Contains(err.Error(), "relay=7") {
		t.Fatalf("expected relay pending count, got %v", err)
	}
}
