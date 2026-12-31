// Package server is the local API and web UI of `failcraft up` and `failcraft ui`. It listens on loopback
// only, trades a per-session URL token for a cookie, checks Host and Origin, never sends CORS headers, and
// requires a CSRF header on every state-changing call.
package server

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"net"
	"net/http"
	"net/http/httputil"
	"net/url"
	"strconv"
	"strings"
	"time"

	"github.com/chinmay29hub/failcraft/cli/internal/engine"
	"github.com/chinmay29hub/failcraft/cli/internal/run"
)

const (
	maxBody   = 1 << 20
	pingEvery = 15 * time.Second
)

type ServiceView struct {
	Name   string `json:"name"`
	Box    string `json:"box"`
	Kind   string `json:"kind"`
	State  string `json:"state"`
	Health string `json:"health"`
}

type StackView struct {
	Sim            string          `json:"sim"`
	DesignID       string          `json:"design_id"`
	Project        string          `json:"project"`
	Services       []ServiceView   `json:"services"`
	DefaultRequest json.RawMessage `json:"default_request"`
}

// RunFunc runs synchronously and saves the run file.
type RunFunc func(ctx context.Context, request []byte, pub run.Publisher) error

type Options struct {
	Port        int
	Token, CSRF string
	Static      fs.FS    // embedded export; exactly one of Static / DevUI
	DevUI       *url.URL // must be http on 127.0.0.1, ::1 or localhost
	CLIVersion  string
	Engine      engine.EngineInfo
	Stack       func(ctx context.Context) (*StackView, error) // nil view → "stack": null
	Run         RunFunc
	Runs        func() ([]run.Meta, error)
	OpenRun     func(id string) ([]byte, error)
}

// Listen listens on 127.0.0.1:<port>; 0 picks a free port. It returns the port in use.
func Listen(port int) (net.Listener, int, error) {
	ln, err := (&net.ListenConfig{}).Listen(context.Background(), "tcp", net.JoinHostPort("127.0.0.1", strconv.Itoa(port)))
	if err != nil {
		return nil, 0, err
	}
	return ln, ln.Addr().(*net.TCPAddr).Port, nil
}

type server struct {
	o   Options
	hub hub
}

func New(o Options) (http.Handler, error) {
	switch {
	case o.Port <= 0 || o.Port > 65535:
		return nil, fmt.Errorf("invalid port %d", o.Port)
	case o.Token == "" || o.CSRF == "":
		return nil, errors.New("the token and the CSRF secret must be set")
	case o.Stack == nil || o.Run == nil || o.Runs == nil || o.OpenRun == nil:
		return nil, errors.New("the Stack, Run, Runs and OpenRun functions must be set")
	case (o.Static == nil) == (o.DevUI == nil):
		return nil, errors.New("set exactly one of the embedded UI and --dev-ui")
	}
	var ui http.Handler
	if o.DevUI != nil {
		p, err := devProxy(o.DevUI)
		if err != nil {
			return nil, err
		}
		ui = p
	} else {
		ui = http.FileServerFS(o.Static)
	}
	s := &server{o: o}
	mux := http.NewServeMux()
	mux.HandleFunc("GET /api/session", s.session)
	mux.HandleFunc("POST /api/runs", s.startRun)
	mux.HandleFunc("GET /api/runs", s.listRuns)
	mux.HandleFunc("GET /api/runs/{id}/events", s.events)
	mux.HandleFunc("POST /api/runs/{id}/cancel", s.cancel)
	mux.HandleFunc("GET /api/runs/{id}/file", s.file)
	mux.Handle("/api/", http.NotFoundHandler()) // the API namespace never reaches the UI
	mux.Handle("/", ui)
	h := csrfHeader(o.CSRF, mux)
	h = http.NewCrossOriginProtection().Handler(h)
	h = auth(o.Token, CookieName(o.Port), h)
	h = hostCheck(o.Port, h)
	return securityHeaders(h), nil
}

// CheckDevUI refuses a --dev-ui URL that is not plain http on a loopback host.
func CheckDevUI(u *url.URL) error {
	if h := strings.ToLower(u.Hostname()); u.Scheme != "http" || (h != "127.0.0.1" && h != "::1" && h != "localhost") {
		return fmt.Errorf("--dev-ui %s: use an http URL on 127.0.0.1, ::1 or localhost", u.Redacted())
	}
	if p := u.Port(); p != "" {
		if n, err := strconv.Atoi(p); err != nil || n < 1 || n > 65535 {
			return fmt.Errorf("--dev-ui %s: the port must be 1..65535", u.Redacted())
		}
	}
	return nil
}

// devProxy forwards the UI to a local dev server (websocket upgrades for HMR included).
func devProxy(u *url.URL) (http.Handler, error) {
	if err := CheckDevUI(u); err != nil {
		return nil, err
	}
	p := &httputil.ReverseProxy{
		Rewrite: func(pr *httputil.ProxyRequest) { pr.SetURL(u) },
		ModifyResponse: func(resp *http.Response) error {
			for k := range resp.Header { // the server never sends CORS headers, not even relayed ones
				if strings.HasPrefix(k, "Access-Control-") {
					delete(resp.Header, k)
				}
			}
			return nil
		},
	}
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		_ = http.NewResponseController(w).SetWriteDeadline(time.Time{}) // an HMR websocket stays open
		p.ServeHTTP(w, r)
	}), nil
}

func writeJSON(w http.ResponseWriter, code int, v any) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(code)
	_ = json.NewEncoder(w).Encode(v)
}

func (s *server) session(w http.ResponseWriter, r *http.Request) {
	st, err := s.o.Stack(r.Context())
	if err != nil {
		http.Error(w, err.Error(), http.StatusInternalServerError)
		return
	}
	writeJSON(w, http.StatusOK, struct {
		CSRF       string            `json:"csrf"`
		CLIVersion string            `json:"cli_version"`
		Engine     engine.EngineInfo `json:"engine"`
		Stack      *StackView        `json:"stack"`
	}{s.o.CSRF, s.o.CLIVersion, s.o.Engine, st})
}

// canonicalDesign returns params.design as canonical JSON (keys sorted, no spaces).
func canonicalDesign(params json.RawMessage) ([]byte, error) {
	var p struct {
		Design any `json:"design"`
	}
	if err := json.Unmarshal(params, &p); err != nil {
		return nil, err
	}
	if p.Design == nil {
		return nil, errors.New("request.params.design is missing")
	}
	return json.Marshal(p.Design)
}

func (s *server) startRun(w http.ResponseWriter, r *http.Request) {
	var body struct {
		Request engine.RunRequest `json:"request"`
	}
	dec := json.NewDecoder(http.MaxBytesReader(w, r.Body, maxBody))
	dec.DisallowUnknownFields()
	err := dec.Decode(&body)
	if err == nil && dec.More() {
		err = errors.New("unexpected data after the body")
	}
	if _, tooBig := errors.AsType[*http.MaxBytesError](err); tooBig {
		http.Error(w, "the body is larger than 1 MiB", http.StatusRequestEntityTooLarge)
		return
	}
	if err != nil {
		http.Error(w, err.Error(), http.StatusBadRequest)
		return
	}
	got, err := canonicalDesign(body.Request.Params)
	if err != nil {
		http.Error(w, err.Error(), http.StatusBadRequest)
		return
	}
	st, err := s.o.Stack(r.Context())
	if err != nil {
		http.Error(w, err.Error(), http.StatusInternalServerError)
		return
	}
	if st == nil {
		http.Error(w, "no stack is up", http.StatusConflict)
		return
	}
	var def engine.RunRequest
	if err := json.Unmarshal(st.DefaultRequest, &def); err != nil {
		http.Error(w, err.Error(), http.StatusInternalServerError)
		return
	}
	want, err := canonicalDesign(def.Params)
	if err != nil {
		http.Error(w, err.Error(), http.StatusInternalServerError)
		return
	}
	if !bytes.Equal(got, want) {
		http.Error(w, "the request's design is not the design of the stack that is up", http.StatusConflict)
		return
	}
	req, err := json.Marshal(body.Request)
	if err != nil {
		http.Error(w, err.Error(), http.StatusBadRequest)
		return
	}
	id, ok := s.hub.start(func(ctx context.Context, pub run.Publisher) error {
		return s.o.Run(ctx, req, pub)
	})
	if !ok {
		http.Error(w, "another run is in progress", http.StatusConflict)
		return
	}
	writeJSON(w, http.StatusAccepted, struct {
		ID string `json:"id"`
	}{id})
}

// events streams a run's update batches as server-sent events: its whole history, then live, until done or error.
func (s *server) events(w http.ResponseWriter, r *http.Request) {
	l := s.hub.get(r.PathValue("id"))
	if l == nil {
		http.NotFound(w, r)
		return
	}
	rc := http.NewResponseController(w)
	_ = rc.SetWriteDeadline(time.Time{}) // a stream outlives the server's write timeout
	w.Header().Set("Content-Type", "text/event-stream")
	w.WriteHeader(http.StatusOK)
	ping := time.NewTicker(pingEvery)
	defer ping.Stop()
	for sent := 0; ; {
		batches, ended, wake := s.hub.since(l, sent)
		for _, b := range batches {
			data, err := json.Marshal(b) // compact: one line
			if err != nil {
				return
			}
			if _, err := fmt.Fprintf(w, "event: updates\ndata: %s\n\n", data); err != nil {
				return
			}
		}
		sent += len(batches)
		if err := rc.Flush(); err != nil || ended {
			return
		}
		select {
		case <-wake:
		case <-ping.C:
			if _, err := io.WriteString(w, ": ping\n\n"); err != nil {
				return
			}
		case <-r.Context().Done():
			return
		}
	}
}

func (s *server) cancel(w http.ResponseWriter, r *http.Request) {
	l := s.hub.get(r.PathValue("id"))
	if l == nil {
		http.NotFound(w, r)
		return
	}
	l.cancel()
	w.WriteHeader(http.StatusAccepted)
}

func (s *server) listRuns(w http.ResponseWriter, _ *http.Request) {
	metas, err := s.o.Runs()
	if err != nil {
		http.Error(w, err.Error(), http.StatusInternalServerError)
		return
	}
	type metaView struct {
		ID      string            `json:"id"`
		Created time.Time         `json:"created"`
		Design  string            `json:"design"`
		Checks  map[string]string `json:"checks"`
	}
	out := make([]metaView, 0, len(metas))
	for _, m := range metas {
		out = append(out, metaView(m))
	}
	writeJSON(w, http.StatusOK, out)
}

// file downloads a saved run file. Any failure, a bad id included, is a 404.
func (s *server) file(w http.ResponseWriter, r *http.Request) {
	id := r.PathValue("id")
	gz, err := s.o.OpenRun(id)
	if err != nil {
		http.NotFound(w, r)
		return
	}
	w.Header().Set("Content-Type", "application/gzip")
	w.Header().Set("Content-Disposition", `attachment; filename="`+id+`.failcraft-run.json.gz"`)
	_, _ = w.Write(gz)
}
