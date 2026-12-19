package flashsale

import (
	"io"
	"net/http"
	"net/http/httptest"
	"testing"
)

func TestRabbitQueueEscapesDefaultVhost(t *testing.T) {
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if want := "/management/api/queues/%2F/orders%2Fpending"; r.URL.EscapedPath() != want {
			t.Errorf("path = %q, want %q", r.URL.EscapedPath(), want)
		}
		if user, password, ok := r.BasicAuth(); !ok || user != "test" || password != "test-password" {
			t.Error("missing queue management credentials")
		}
		_, _ = io.WriteString(w, `{"messages_ready":7,"messages_unacknowledged":2}`)
	}))
	defer server.Close()
	admin := RabbitAdmin{BaseURL: server.URL + "/management/", User: "test", Password: "test-password"}
	ready, inflight, err := admin.Queue(t.Context(), "orders/pending")
	if err != nil || ready != 7 || inflight != 2 {
		t.Fatalf("Queue = (%d, %d, %v)", ready, inflight, err)
	}
}
