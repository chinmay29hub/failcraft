package run

import (
	"context"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"slices"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/chinmay29hub/failcraft/cli/internal/docker"
	"github.com/chinmay29hub/failcraft/cli/internal/faults"
)

// callLog is one ordered record of what every fake was asked.
type callLog struct {
	mu    sync.Mutex
	calls []string
}

func (l *callLog) add(s string) {
	l.mu.Lock()
	l.calls = append(l.calls, s)
	l.mu.Unlock()
}

func (l *callLog) all() []string {
	l.mu.Lock()
	defer l.mu.Unlock()
	return slices.Clone(l.calls)
}

// inflightServer answers GET /admin/snapshot with the next value of seq (the last one repeats) and logs each
// poll as "<name> <value>".
func inflightServer(t *testing.T, log *callLog, name string, seq ...int) *httptest.Server {
	t.Helper()
	var mu sync.Mutex
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Method != http.MethodGet || r.URL.Path != "/admin/snapshot" {
			http.NotFound(w, r)
			return
		}
		mu.Lock()
		v := seq[0]
		if len(seq) > 1 {
			seq = seq[1:]
		}
		mu.Unlock()
		log.add(fmt.Sprintf("%s %d", name, v))
		_, _ = fmt.Fprintf(w, `{"payments":[],"inflight":%d}`, v)
	}))
	t.Cleanup(srv.Close)
	return srv
}

// Work outlives its client: a checkout replica can still be busy, or have requests queued, when fakepay is
// already idle. The drain waits for all of them.
func TestDrainWaitsUntilEveryServiceIsIdle(t *testing.T) {
	log := &callLog{}
	c1 := inflightServer(t, log, "c1", 3, 1, 0)
	c2 := inflightServer(t, log, "c2", 0)
	pay := inflightServer(t, log, "pay", 0)
	d := Deps{HTTP: http.DefaultClient, Endpoints: Endpoints{Checkouts: []string{c1.URL, c2.URL}, Fakepay: pay.URL}}
	if err := d.drain(t.Context(), 5*time.Second); err != nil {
		t.Fatal(err)
	}
	got := log.all()
	if !slices.Contains(got, "c1 0") || !slices.Contains(got, "c2 0") || !slices.Contains(got, "pay 0") {
		t.Fatalf("polls %v: want every service seen idle", got)
	}
	// The last pass saw every service idle, checkouts before fakepay (an idle checkout starts no payment).
	if tail := got[len(got)-3:]; !slices.Equal(tail, []string{"c1 0", "c2 0", "pay 0"}) {
		t.Fatalf("last pass %v", tail)
	}
}

func TestDrainTimesOutWithAClearError(t *testing.T) {
	c := inflightServer(t, &callLog{}, "c", 7)
	d := Deps{HTTP: http.DefaultClient, Endpoints: Endpoints{Checkouts: []string{c.URL}}}
	start := time.Now()
	err := d.drain(t.Context(), 300*time.Millisecond)
	if err == nil || !strings.Contains(err.Error(), c.URL) || !strings.Contains(err.Error(), "7 requests in flight") {
		t.Fatalf("err = %v", err)
	}
	if took := time.Since(start); took > 2*time.Second {
		t.Fatalf("took %s", took)
	}
}

// A CLI killed during a fault run leaves Postgres paused or a toxic in place. The next run undoes it
// (Toxiproxy reset, unpause, start), even though it has no faults of its own, then drains.
func TestRecoverUndoesLeftoverFaultsThenDrains(t *testing.T) {
	log := &callLog{}
	toxi := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		_, _ = io.Copy(io.Discard, r.Body)
		log.add("toxiproxy " + r.Method + " " + r.URL.Path)
		w.WriteHeader(http.StatusNoContent)
	}))
	t.Cleanup(toxi.Close)
	exec := func(_ context.Context, _ io.Writer, args ...string) ([]byte, error) {
		log.add("docker " + strings.Join(args, " "))
		return nil, nil
	}
	checkout := inflightServer(t, log, "checkout", 1, 0)
	d := Deps{
		HTTP:      http.DefaultClient,
		Endpoints: Endpoints{Checkouts: []string{checkout.URL}},
		Faults: &faults.Executor{
			Toxi: &faults.Toxiproxy{Base: toxi.URL}, Docker: docker.Client{Exec: exec}, Project: "p",
			Targets: map[string]faults.Target{"stock_store": {Proxies: []string{"stock_store-pg"}, Services: []string{"pg"}}},
		},
	}
	if err := d.recover(t.Context()); err != nil {
		t.Fatal(err)
	}
	want := []string{"toxiproxy POST /reset", "docker compose -p p unpause pg", "docker compose -p p start pg", "checkout 1", "checkout 0"}
	if got := log.all(); !slices.Equal(got, want) {
		t.Fatalf("calls %v\nwant  %v", got, want)
	}

	// Without a fault proxy there is nothing to undo: only the drain.
	log2 := &callLog{}
	d = Deps{HTTP: http.DefaultClient, Endpoints: Endpoints{Checkouts: []string{inflightServer(t, log2, "checkout", 0).URL}}}
	if err := d.recover(t.Context()); err != nil {
		t.Fatal(err)
	}
	if got := log2.all(); !slices.Equal(got, []string{"checkout 0"}) {
		t.Fatalf("calls %v", got)
	}
}

// A stack that cannot work off its backlog says what to do next, from the drain and from recover.
func TestDrainAndRecoverTimeoutsHintAtRestart(t *testing.T) {
	c := inflightServer(t, &callLog{}, "c", 7)
	d := Deps{HTTP: http.DefaultClient, Endpoints: Endpoints{Checkouts: []string{c.URL}}}
	const hint = "run `failcraft down` then `failcraft up`"
	if err := d.drain(t.Context(), 100*time.Millisecond); err == nil || !strings.Contains(err.Error(), hint) {
		t.Fatalf("drain: %v", err)
	}
	old := drainMax
	drainMax = 100 * time.Millisecond
	t.Cleanup(func() { drainMax = old })
	if err := d.recover(t.Context()); err == nil || !strings.Contains(err.Error(), hint) {
		t.Fatalf("recover: %v", err)
	}
}

// A checkout image from before /admin/snapshot answers 404: say so instead of "status 404".
func TestSnapshotNotFoundMeansOlderImages(t *testing.T) {
	srv := httptest.NewServer(http.NotFoundHandler())
	t.Cleanup(srv.Close)
	_, err := Deps{HTTP: http.DefaultClient}.snapshot(t.Context(), srv.URL)
	if err == nil || !strings.Contains(err.Error(), "stack images are older than this CLI; re-run `failcraft up`") {
		t.Fatalf("err = %v", err)
	}
}

func TestSettleKeepsScheduledWorkInTheLedger(t *testing.T) {
	checkout := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch r.URL.Path {
		case "/admin/snapshot":
			_, _ = fmt.Fprint(w, `{"inflight":0}`)
		case "/admin/background":
			_, _ = fmt.Fprint(w, `{"outstanding":1}`)
		default:
			http.NotFound(w, r)
		}
	}))
	t.Cleanup(checkout.Close)
	pay := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != "/admin/snapshot" {
			http.NotFound(w, r)
			return
		}
		_, _ = fmt.Fprint(w, `{"inflight":0,"scheduled":2}`)
	}))
	t.Cleanup(pay.Close)
	d := Deps{HTTP: http.DefaultClient, Endpoints: Endpoints{Checkouts: []string{checkout.URL}, Fakepay: pay.URL}}
	n, err := d.settle(t.Context(), 30*time.Millisecond)
	if n != 3 || err != nil {
		t.Fatalf("settled with %d remaining and %v, want 3 and no error", n, err)
	}
}

func TestSettleRejectsRequestsStillInFlight(t *testing.T) {
	checkout := inflightServer(t, &callLog{}, "checkout", 2)
	d := Deps{HTTP: http.DefaultClient, Endpoints: Endpoints{Checkouts: []string{checkout.URL}}}
	if _, err := d.settle(t.Context(), 30*time.Millisecond); err == nil || !strings.Contains(err.Error(), "2 requests in flight") {
		t.Fatalf("err = %v", err)
	}
}

// A failover leaves every checkout pod unready for a while: the drain waits for one instead of failing the run.
func TestDrainWaitsForCheckoutsToBecomeReady(t *testing.T) {
	c := inflightServer(t, &callLog{}, "c", 0)
	var calls int
	d := Deps{HTTP: http.DefaultClient, Endpoints: Endpoints{ListCheckouts: func(context.Context) ([]string, error) {
		if calls++; calls < 3 {
			return nil, nil
		}
		return []string{c.URL}, nil
	}}}
	if err := d.drain(t.Context(), time.Second); err != nil || calls < 3 {
		t.Fatalf("drain: %v after %d lists", err, calls)
	}
}
