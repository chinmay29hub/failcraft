package faults

import (
	"context"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"strconv"
	"strings"
	"testing"
	"time"

	"github.com/chinmay29hub/failcraft/cli/internal/docker"
)

func TestKillPatroniLeaderPicksLeader(t *testing.T) {
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != "/cluster" {
			t.Errorf("path %s", r.URL.Path)
		}
		fmt.Fprint(w, `{"members":[{"name":"pg-0","role":"replica"},{"name":"pg-1","role":"leader"}]}`)
	}))
	defer srv.Close()
	port, _ := strconv.Atoi(srv.URL[strings.LastIndex(srv.URL, ":")+1:])
	var killed string
	d := docker.Client{Exec: func(_ context.Context, _ io.Writer, args ...string) ([]byte, error) {
		cmd := strings.Join(args, " ")
		if strings.Contains(cmd, " ps ") {
			return []byte(fmt.Sprintf(`[{"Service":"pg-etcd-0","State":"running"},{"Service":"pg-0","State":"running","Publishers":[{"TargetPort":8008,"PublishedPort":%d}]}]`, port)), nil
		}
		killed = cmd
		return nil, nil
	}}
	got, err := KillPatroniLeader(context.Background(), d, "p", "pg")
	if err != nil || got != "pg-1" || !strings.HasSuffix(killed, "kill -s SIGKILL pg-1") {
		t.Fatalf("got %q, %v, killed %q", got, err, killed)
	}
}

// patroniFake serves GET /cluster, records docker argv, and answers PGOrders from a script.
func patroniFake(t *testing.T, calls *[]string) (docker.Client, int) {
	t.Helper()
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		fmt.Fprint(w, `{"members":[{"name":"pg-0","role":"leader"},{"name":"pg-1","role":"replica"}]}`)
	}))
	t.Cleanup(srv.Close)
	port, _ := strconv.Atoi(srv.URL[strings.LastIndex(srv.URL, ":")+1:])
	return docker.Client{Exec: func(_ context.Context, _ io.Writer, args ...string) ([]byte, error) {
		cmd := strings.Join(args, " ")
		if strings.Contains(cmd, " ps ") {
			return []byte(fmt.Sprintf(`[{"Service":"pg-0","State":"running","Publishers":[{"TargetPort":8008,"PublishedPort":%d}]}]`, port)), nil
		}
		*calls = append(*calls, cmd)
		return nil, nil
	}}, port
}

func TestFailoverPatroniCountsLostCommits(t *testing.T) {
	var calls []string
	d, _ := patroniFake(t, &calls)
	var reqs []string
	tx := &Toxiproxy{Base: "http://x", HTTP: &http.Client{Transport: roundTrip(func(r *http.Request) {
		b, _ := io.ReadAll(r.Body)
		reqs = append(reqs, r.Method+" "+r.URL.Path+" "+string(b))
	})}}
	counts := []struct {
		n   int64
		err error
	}{{120, nil}, {0, errors.New("not a primary")}, {97, nil}} // before; HAProxy still on the dead leader; promoted
	var lost uint64
	x := Executor{
		Toxi: tx, Docker: d, Project: "p",
		Targets: map[string]Target{"stock_store": {Proxies: []string{"stock_store-pg"}, Services: []string{"pg"}, CNPG: "pg"}},
		PGOrders: func(context.Context) (int64, error) {
			c := counts[0]
			counts = counts[1:]
			return c.n, c.err
		},
		Counter: func(id string, n uint64) {
			if id != `failover_lost_writes_total{box="pg"}` {
				t.Errorf("counter %s", id)
			}
			lost = n
		},
	}
	revert, kind, err := x.failoverPatroni(t.Context(), x.Targets["stock_store"])
	if err != nil || kind != "start" || revert == nil {
		t.Fatalf("revert %v, %q, %v", revert != nil, kind, err)
	}
	if lost != 23 {
		t.Errorf("lost = %d, want 23 (120 acked before, 97 on the promoted node)", lost)
	}
	if len(calls) != 1 || !strings.HasSuffix(calls[0], "kill -s SIGKILL pg-0") {
		t.Errorf("docker calls %v", calls)
	}
	// clients are fenced, the leader's WAL stream is cut, then both come back once the new primary answers
	joined := strings.Join(reqs, "\n")
	for _, want := range []string{
		`POST /proxies/stock_store-pg {"enabled":false}`, `POST /proxies/replication-pg-0 {"enabled":false}`,
		`POST /proxies/stock_store-pg {"enabled":true}`,
	} {
		if !strings.Contains(joined, want) {
			t.Errorf("toxiproxy requests lack %q:\n%s", want, joined)
		}
	}
}

func TestFailoverPatroniGivesUpWhenNoPrimaryReturns(t *testing.T) {
	var calls []string
	d, _ := patroniFake(t, &calls)
	tx := &Toxiproxy{Base: "http://x", HTTP: &http.Client{Transport: roundTrip(func(*http.Request) {})}}
	old := patroniPromoteTimeout
	patroniPromoteTimeout = -revertTimeout + 300*time.Millisecond // the context lasts 300 ms
	t.Cleanup(func() { patroniPromoteTimeout = old })
	n := 0
	x := Executor{
		Toxi: tx, Docker: d, Project: "p",
		Targets: map[string]Target{"stock_store": {Proxies: []string{"stock_store-pg"}, CNPG: "pg"}},
		PGOrders: func(context.Context) (int64, error) {
			if n++; n == 1 {
				return 5, nil
			}
			return 0, errors.New("connection refused")
		},
	}
	_, _, err := x.failoverPatroni(t.Context(), x.Targets["stock_store"])
	if err == nil || !strings.Contains(err.Error(), "no promoted primary") {
		t.Fatalf("err = %v, want no promoted primary", err)
	}
	if last := calls[len(calls)-1]; !strings.HasSuffix(last, "start pg-0") {
		t.Errorf("the killed leader was not started again: %v", calls)
	}
}

type roundTrip func(*http.Request)

func (f roundTrip) RoundTrip(r *http.Request) (*http.Response, error) {
	f(r)
	return &http.Response{StatusCode: 200, Body: io.NopCloser(strings.NewReader("{}")), Header: http.Header{}}, nil
}
