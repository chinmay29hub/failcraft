package gate

import (
	"bytes"
	"context"
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/chinmay29hub/failcraft/services/internal/svc"
)

func TestTicketRejectsForgeryAndWrongIdentity(t *testing.T) {
	key := bytes.Repeat([]byte{1}, 32)
	ticket := Ticket{Box: "room", Buyer: 7, Seq: 1, ExpNs: 20, Run: "run"}
	value := Sign(key, ticket)
	if decoded, err := Verify(key, value, "room", 7, 19); err != nil || decoded != ticket {
		t.Fatalf("verify = %+v, %v", decoded, err)
	}
	payload, signature, _ := strings.Cut(value, ".")
	for _, tc := range []struct {
		name, value, box string
		key              []byte
		buyer            uint32
		now              int64
	}{
		{"different payload", "A" + payload + "." + signature, "room", key, 7, 19},
		{"different key", value, "room", bytes.Repeat([]byte{2}, 32), 7, 19},
		{"different box", value, "another", key, 7, 19},
		{"different buyer", value, "room", key, 8, 19},
		{"expired", value, "room", key, 7, 20},
	} {
		t.Run(tc.name, func(t *testing.T) {
			if _, err := Verify(tc.key, tc.value, tc.box, tc.buyer, tc.now); err == nil {
				t.Fatal("expected rejection")
			}
		})
	}
}

func TestGateRequiresStartAndRefusesOldRunCookie(t *testing.T) {
	received := make(chan string, 1)
	proofs := make(chan string, 1)
	upstream := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		body, err := io.ReadAll(r.Body)
		if err != nil {
			t.Error(err)
		}
		received <- r.Header.Get("Cookie") + string(body)
		proofs <- r.Header.Get(AdmissionHeader)
		svc.WriteJSON(w, http.StatusOK, map[string]string{"outcome": "ok"})
	}))
	t.Cleanup(upstream.Close)
	g, handler := testGate(t, upstream.URL)

	checkout := func(cookie *http.Cookie) *httptest.ResponseRecorder {
		req := httptest.NewRequestWithContext(t.Context(), http.MethodPost, "/checkout", strings.NewReader(`{"buyer":7,"sku":"a"}`))
		if cookie != nil {
			req.AddCookie(cookie)
		}
		req.AddCookie(&http.Cookie{Name: "other", Value: "keep", HttpOnly: true, Secure: true, SameSite: http.SameSiteStrictMode})
		out := httptest.NewRecorder()
		handler.ServeHTTP(out, req)
		return out
	}
	if out := checkout(nil); out.Code != http.StatusServiceUnavailable {
		t.Fatalf("before start = %d, want 503", out.Code)
	}
	runAdmin(t, handler, "/admin/start", "")
	queued := checkout(nil)
	ticket := responseTicket(t, queued)
	runAdmin(t, handler, "/admin/reset", `{"seed":7,"stock":10,"epoch":"second-run"}`)
	runAdmin(t, handler, "/admin/start", "")
	fresh := responseTicket(t, checkout(ticket))
	if fresh.Value == ticket.Value {
		t.Fatal("new run reused old cookie")
	}
	select {
	case body := <-received:
		t.Fatalf("old ticket reached upstream: %s", body)
	default:
	}
	out := checkout(fresh)
	if out.Code != http.StatusOK {
		t.Fatalf("admitted checkout = %d: %s", out.Code, out.Body)
	}
	if got := <-received; got != `other=keep{"buyer":7,"sku":"a"}` {
		t.Fatalf("forwarded request = %q", got)
	}
	proof, err := Verify(g.key, <-proofs, g.box, 7, time.Now().UnixNano())
	if err != nil || !proof.Admitted || proof.Run != "second-run" {
		t.Fatalf("admission proof = %+v, %v", proof, err)
	}
}

func TestGateProxyCompletesAfterClientCancellation(t *testing.T) {
	upstream := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if err := r.Context().Err(); err != nil {
			t.Error(err)
		}
		svc.WriteJSON(w, http.StatusOK, map[string]string{"outcome": "ok"})
	}))
	t.Cleanup(upstream.Close)
	g, handler := testGate(t, upstream.URL)
	runAdmin(t, handler, "/admin/start", "")
	queued := httptest.NewRecorder()
	handler.ServeHTTP(queued, httptest.NewRequestWithContext(t.Context(), http.MethodPost, "/checkout", strings.NewReader(`{"buyer":7}`)))
	ticket := responseTicket(t, queued)

	// The room earns its first slot before the poll. Advance the gate's clock instead of sleeping.
	g.mu.Lock()
	g.started = g.started.Add(-time.Second)
	g.mu.Unlock()
	ctx, cancel := context.WithCancel(t.Context())
	req := httptest.NewRequestWithContext(ctx, http.MethodPost, "/checkout", strings.NewReader(`{"buyer":7}`))
	req.AddCookie(ticket)
	cancel()
	out := httptest.NewRecorder()
	handler.ServeHTTP(out, req)
	if out.Code != http.StatusOK || !strings.Contains(out.Body.String(), `"outcome":"ok"`) {
		t.Fatalf("proxy after client cancellation = %d %s", out.Code, out.Body)
	}
	if active := g.metrics.Drain().Gauges[svc.MetricID("active_sessions", "box", "room")]; active != 0 {
		t.Fatalf("terminal checkout left %g active sessions", active)
	}
}

func testGate(t *testing.T, upstream string) (*Gate, http.Handler) {
	t.Helper()
	metrics := svc.NewMetrics()
	room, err := NewWaitingRoom(WaitingConfig{
		Mode: "fifo", OutflowPerSecond: 1_000_000_000, SessionMS: 1000, PollMS: 1000, Datacenters: 1,
	}, "room", metrics)
	if err != nil {
		t.Fatal(err)
	}
	g, err := New(Config{BoxID: "room", Upstream: upstream}, make([]byte, 32), room, metrics)
	if err != nil {
		t.Fatal(err)
	}
	return g, g.Handler()
}

func runAdmin(t *testing.T, h http.Handler, path, body string) {
	t.Helper()
	out := httptest.NewRecorder()
	h.ServeHTTP(out, httptest.NewRequestWithContext(t.Context(), http.MethodPost, path, strings.NewReader(body)))
	if out.Code != http.StatusNoContent {
		t.Fatalf("%s = %d: %s", path, out.Code, out.Body)
	}
}

func responseTicket(t *testing.T, response *httptest.ResponseRecorder) *http.Cookie {
	t.Helper()
	resp := response.Result()
	defer func() { _ = resp.Body.Close() }()
	cookies := resp.Cookies()
	if response.Code != http.StatusAccepted || len(cookies) != 1 || cookies[0].Name != cookieName ||
		!cookies[0].HttpOnly || cookies[0].SameSite != http.SameSiteStrictMode {
		t.Fatalf("expected queued response with gate cookie, got %d %s", response.Code, response.Body)
	}
	return cookies[0]
}
