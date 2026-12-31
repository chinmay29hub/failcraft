package server

import (
	"bufio"
	"bytes"
	"compress/gzip"
	"context"
	"encoding/json"
	"io"
	"io/fs"
	"net"
	"net/http"
	"net/http/httptest"
	"net/url"
	"strconv"
	"strings"
	"testing"
	"testing/fstest"
	"time"

	"github.com/chinmay29hub/failcraft/cli/internal/assets"
	"github.com/chinmay29hub/failcraft/cli/internal/engine"
	"github.com/chinmay29hub/failcraft/cli/internal/run"
)

const (
	testPort   = 4242
	testToken  = "tok-0123456789"
	testCSRF   = "csrf-0123456789"
	testDesign = `{"boxes":[{"id":"b","kind":"buyers"},{"id":"lb","kind":"load_balancer"}],"links":[{"from":"b","to":"lb","role":"entry"}]}`
)

// sameDesign is testDesign with its keys in another order: equal as canonical JSON.
const sameDesign = `{"links":[{"role":"entry","to":"lb","from":"b"}],"boxes":[{"kind":"buyers","id":"b"},{"kind":"load_balancer","id":"lb"}]}`

func request(design string) string {
	return `{"schema_version":1,"sim":"flashsale","engine":"exact","seed":"000000000000002a","duration_ms":10000,"params":{"design":` +
		design + `,"scenario":{}}}`
}

var testStatic = fstest.MapFS{
	"lab/real/index.html":                        {Data: []byte("<html>real lab</html>")},
	"_next/static/a.js":                          {Data: []byte("console.log(1)")},
	"engine/0.1.0/failcraft_engine_wasm_bg.wasm": {Data: []byte("\x00asm\x01\x00\x00\x00")},
}

func doneRun(_ context.Context, _ []byte, pub run.Publisher) error {
	pub([]json.RawMessage{run.Done(engine.RunSummary{})})
	return nil
}

func testOptions(port int) Options {
	return Options{
		Port: port, Token: testToken, CSRF: testCSRF, Static: testStatic, CLIVersion: "test",
		Engine: engine.EngineInfo{EngineVersion: "0.1.0", ProtocolVersion: 1, Sims: []string{"flashsale"}},
		Stack: func(context.Context) (*StackView, error) {
			return &StackView{Sim: "flashsale", DesignID: "01-naive-rmw", Project: "failcraft-flashsale",
				Services:       []ServiceView{{Name: "lb", Box: "lb", Kind: "load_balancer", State: "running", Health: "healthy"}},
				DefaultRequest: json.RawMessage(request(testDesign))}, nil
		},
		Run:     doneRun,
		Runs:    func() ([]run.Meta, error) { return nil, nil },
		OpenRun: func(id string) ([]byte, error) { return nil, fs.ErrNotExist },
	}
}

func newHandler(t *testing.T, edit func(*Options)) http.Handler {
	t.Helper()
	o := testOptions(testPort)
	if edit != nil {
		edit(&o)
	}
	h, err := New(o)
	if err != nil {
		t.Fatal(err)
	}
	return h
}

// newReq is an authenticated request to the test port; POSTs carry the CSRF header.
func newReq(t *testing.T, method, target, body string) *http.Request {
	t.Helper()
	r := httptest.NewRequestWithContext(t.Context(), method, target, strings.NewReader(body))
	r.Host = "127.0.0.1:" + strconv.Itoa(testPort)
	r.Header.Add("Cookie", CookieName(testPort)+"="+testToken)
	if method == http.MethodPost {
		r.Header.Set("X-Failcraft-CSRF", testCSRF)
	}
	return r
}

func serve(h http.Handler, r *http.Request) *httptest.ResponseRecorder {
	w := httptest.NewRecorder()
	h.ServeHTTP(w, r)
	return w
}

func TestListenIsLoopbackOnly(t *testing.T) {
	ln, port, err := Listen(0)
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = ln.Close() }()
	addr := ln.Addr().(*net.TCPAddr)
	if !addr.IP.Equal(net.IPv4(127, 0, 0, 1)) || port == 0 || addr.Port != port {
		t.Fatalf("listening on %s, port %d", addr, port)
	}
}

func TestTokenExchangeSetsStrictCookieAndRedirects(t *testing.T) {
	h := newHandler(t, nil)
	r := httptest.NewRequestWithContext(t.Context(), http.MethodGet, "/lab/real/?token="+testToken, nil)
	r.Host = "127.0.0.1:" + strconv.Itoa(testPort)
	w := serve(h, r)
	if w.Code != http.StatusSeeOther || w.Header().Get("Location") != "/lab/real/" {
		t.Fatalf("status %d, Location %q", w.Code, w.Header().Get("Location"))
	}
	raw := w.Header().Get("Set-Cookie")
	for _, want := range []string{"failcraft_session_4242=" + testToken, "Path=/", "HttpOnly", "SameSite=Strict"} {
		if !strings.Contains(raw, want) {
			t.Errorf("Set-Cookie %q lacks %q", raw, want)
		}
	}
	if CookieName(4242) != "failcraft_session_4242" {
		t.Fatalf("CookieName: %q", CookieName(4242))
	}
	// A scheme-relative path never becomes an off-site redirect.
	r = httptest.NewRequestWithContext(t.Context(), http.MethodGet, "//evil.example/?token="+testToken, nil)
	r.Host = "127.0.0.1:" + strconv.Itoa(testPort)
	if loc := serve(h, r).Header().Get("Location"); loc != "/evil.example/" {
		t.Fatalf("Location %q", loc)
	}
}

func TestWrongTokenAndNoCookieAre401(t *testing.T) {
	h := newHandler(t, nil)
	host := "127.0.0.1:" + strconv.Itoa(testPort)
	wrong := httptest.NewRequestWithContext(t.Context(), http.MethodGet, "/lab/real/?token=nope", nil)
	wrong.Host = host
	if w := serve(h, wrong); w.Code != http.StatusUnauthorized || w.Header().Get("Set-Cookie") != "" {
		t.Fatalf("wrong token: %d, Set-Cookie %q", w.Code, w.Header().Get("Set-Cookie"))
	}
	none := httptest.NewRequestWithContext(t.Context(), http.MethodGet, "/api/session", nil)
	none.Host = host
	w := serve(h, none)
	if w.Code != http.StatusUnauthorized || !strings.Contains(w.Body.String(), "Open the URL printed by `failcraft up` or `failcraft ui`.") {
		t.Fatalf("no cookie: %d %q", w.Code, w.Body)
	}
	bad := httptest.NewRequestWithContext(t.Context(), http.MethodGet, "/api/session", nil)
	bad.Host = host
	bad.Header.Add("Cookie", CookieName(testPort)+"=nope")
	if w := serve(h, bad); w.Code != http.StatusUnauthorized {
		t.Fatalf("wrong cookie: %d", w.Code)
	}
}

func TestHostAllowlist(t *testing.T) {
	h := newHandler(t, nil)
	for host, want := range map[string]int{
		"127.0.0.1:4242":    http.StatusOK,
		"localhost:4242":    http.StatusOK,
		"evil.example:4242": http.StatusForbidden,
		"127.0.0.1:4243":    http.StatusForbidden,
		"":                  http.StatusForbidden,
	} {
		r := newReq(t, http.MethodGet, "/api/session", "")
		r.Host = host
		if got := serve(h, r).Code; got != want {
			t.Errorf("Host %q: %d, want %d", host, got, want)
		}
	}
}

func TestCrossOriginPostRejected(t *testing.T) {
	h := newHandler(t, nil)
	r := newReq(t, http.MethodPost, "/api/runs", `{"request":`+request(testDesign)+`}`)
	r.Header.Set("Origin", "http://evil.example")
	if got := serve(h, r).Code; got != http.StatusForbidden {
		t.Fatalf("Origin evil.example: %d", got)
	}
	r = newReq(t, http.MethodPost, "/api/runs", `{"request":`+request(testDesign)+`}`)
	r.Header.Set("Sec-Fetch-Site", "cross-site")
	if got := serve(h, r).Code; got != http.StatusForbidden {
		t.Fatalf("Sec-Fetch-Site cross-site: %d", got)
	}
}

func TestCSRFHeaderRequired(t *testing.T) {
	h := newHandler(t, nil)
	body := `{"request":` + request(testDesign) + `}`
	r := newReq(t, http.MethodPost, "/api/runs", body)
	r.Header.Del("X-Failcraft-CSRF")
	if got := serve(h, r).Code; got != http.StatusForbidden {
		t.Fatalf("no CSRF header: %d", got)
	}
	r = newReq(t, http.MethodPost, "/api/runs", body)
	r.Header.Set("X-Failcraft-CSRF", "nope")
	if got := serve(h, r).Code; got != http.StatusForbidden {
		t.Fatalf("wrong CSRF header: %d", got)
	}
	w := serve(h, newReq(t, http.MethodPost, "/api/runs", body))
	var resp struct{ ID string }
	if w.Code != http.StatusAccepted || json.Unmarshal(w.Body.Bytes(), &resp) != nil || resp.ID == "" {
		t.Fatalf("right CSRF header: %d %q", w.Code, w.Body)
	}
}

func TestNoCORSHeadersEver(t *testing.T) {
	h := newHandler(t, nil)
	reqs := []*http.Request{
		newReq(t, http.MethodOptions, "/api/runs", ""),
		newReq(t, http.MethodGet, "/api/session", ""),
		newReq(t, http.MethodGet, "/lab/real/", ""),
		newReq(t, http.MethodPost, "/api/runs", `{"request":`+request(testDesign)+`}`),
	}
	anon := httptest.NewRequestWithContext(t.Context(), http.MethodOptions, "/api/session", nil)
	anon.Host = "127.0.0.1:4242"
	reqs = append(reqs, anon)
	for _, r := range reqs {
		r.Header.Set("Origin", "http://evil.example")
		r.Header.Set("Access-Control-Request-Method", "POST")
		w := serve(h, r)
		for k := range w.Header() {
			if strings.HasPrefix(k, "Access-Control-") {
				t.Errorf("%s %s (%d) sets %s", r.Method, r.URL, w.Code, k)
			}
		}
	}
}

func TestSecurityHeaders(t *testing.T) {
	h := newHandler(t, nil)
	evil := newReq(t, http.MethodGet, "/api/session", "")
	evil.Host = "evil.example"
	anon := httptest.NewRequestWithContext(t.Context(), http.MethodGet, "/lab/real/", nil)
	anon.Host = "127.0.0.1:4242"
	for _, r := range []*http.Request{newReq(t, http.MethodGet, "/api/session", ""), newReq(t, http.MethodGet, "/lab/real/", ""), evil, anon} {
		w := serve(h, r)
		for k, v := range map[string]string{
			"X-Content-Type-Options":  "nosniff",
			"Referrer-Policy":         "no-referrer",
			"X-Frame-Options":         "DENY",
			"Content-Security-Policy": "frame-ancestors 'none'",
		} {
			if got := w.Header().Get(k); got != v {
				t.Errorf("%s (%d): %s = %q, want %q", r.URL, w.Code, k, got, v)
			}
		}
		if strings.HasPrefix(r.URL.Path, "/api/") && w.Header().Get("Cache-Control") != "no-store" {
			t.Errorf("%s: Cache-Control %q", r.URL, w.Header().Get("Cache-Control"))
		}
	}
}

func TestSessionReportsCSRFEngineAndStack(t *testing.T) {
	w := serve(newHandler(t, nil), newReq(t, http.MethodGet, "/api/session", ""))
	var s struct {
		CSRF       string            `json:"csrf"`
		CLIVersion string            `json:"cli_version"`
		Engine     engine.EngineInfo `json:"engine"`
		Stack      *StackView        `json:"stack"`
	}
	if w.Code != http.StatusOK || json.Unmarshal(w.Body.Bytes(), &s) != nil {
		t.Fatalf("%d %q", w.Code, w.Body)
	}
	if s.CSRF != testCSRF || s.CLIVersion != "test" || s.Engine.EngineVersion != "0.1.0" || s.Stack == nil ||
		s.Stack.DesignID != "01-naive-rmw" || s.Stack.Services[0].Health != "healthy" {
		t.Fatalf("session: %s", w.Body)
	}
	w = serve(newHandler(t, func(o *Options) {
		o.Stack = func(context.Context) (*StackView, error) { return nil, nil }
	}), newReq(t, http.MethodGet, "/api/session", ""))
	if !strings.Contains(w.Body.String(), `"stack":null`) {
		t.Fatalf("no stack: %s", w.Body)
	}
}

func TestStaticServesWasmMimeAndNextAssets(t *testing.T) {
	h := newHandler(t, nil)
	for _, p := range []string{"/lab/real/", "/_next/static/a.js", "/engine/0.1.0/failcraft_engine_wasm_bg.wasm"} {
		if w := serve(h, newReq(t, http.MethodGet, p, "")); w.Code != http.StatusOK {
			t.Errorf("%s: %d", p, w.Code)
		}
	}
	w := serve(h, newReq(t, http.MethodGet, "/engine/0.1.0/failcraft_engine_wasm_bg.wasm", ""))
	if ct := w.Header().Get("Content-Type"); ct != "application/wasm" {
		t.Fatalf("wasm Content-Type %q", ct)
	}
	if w := serve(h, newReq(t, http.MethodGet, "/api/nope", "")); w.Code != http.StatusNotFound {
		t.Fatalf("/api/nope: %d", w.Code)
	}
}

func TestEmbeddedWebIncludesNextDir(t *testing.T) {
	web, err := assets.Web()
	if err != nil {
		t.Skip("run make cli-web")
	}
	if _, err := fs.Stat(web, "_next"); err != nil {
		t.Fatal(err)
	}
}

// live is New(o) served on a real loopback port, so streams arrive as they are written.
type live struct {
	base string
	port int
	c    *http.Client
}

func liveServer(t *testing.T, edit func(*Options)) live {
	t.Helper()
	ln, port, err := Listen(0)
	if err != nil {
		t.Fatal(err)
	}
	o := testOptions(port)
	if edit != nil {
		edit(&o)
	}
	h, err := New(o)
	if err != nil {
		t.Fatal(err)
	}
	srv := httptest.NewUnstartedServer(h)
	_ = srv.Listener.Close()
	srv.Listener = ln
	srv.Start()
	t.Cleanup(srv.Close)
	return live{base: srv.URL, port: port, c: srv.Client()}
}

// do sends an authenticated request with the CSRF header; the caller closes the body.
func (l live) do(t *testing.T, method, path, body string) *http.Response {
	t.Helper()
	r, err := http.NewRequestWithContext(t.Context(), method, l.base+path, strings.NewReader(body))
	if err != nil {
		t.Fatal(err)
	}
	r.Header.Add("Cookie", CookieName(l.port)+"="+testToken)
	r.Header.Set("X-Failcraft-CSRF", testCSRF)
	resp, err := l.c.Do(r)
	if err != nil {
		t.Fatal(err)
	}
	return resp
}

func (l live) call(t *testing.T, method, path, body string) (int, string) {
	t.Helper()
	resp := l.do(t, method, path, body)
	defer func() { _ = resp.Body.Close() }()
	b, _ := io.ReadAll(resp.Body)
	return resp.StatusCode, string(b)
}

func (l live) startRun(t *testing.T) string {
	t.Helper()
	code, body := l.call(t, http.MethodPost, "/api/runs", `{"request":`+request(sameDesign)+`}`)
	var resp struct{ ID string }
	if code != http.StatusAccepted || json.Unmarshal([]byte(body), &resp) != nil {
		t.Fatalf("POST /api/runs: %d %s", code, body)
	}
	return resp.ID
}

// events reads one run's event stream to its end and returns the data line of each event.
func (l live) events(t *testing.T, id string) []string {
	t.Helper()
	resp := l.do(t, http.MethodGet, "/api/runs/"+id+"/events", "")
	defer func() { _ = resp.Body.Close() }()
	if resp.StatusCode != http.StatusOK || resp.Header.Get("Content-Type") != "text/event-stream" {
		t.Fatalf("events: %d %q", resp.StatusCode, resp.Header.Get("Content-Type"))
	}
	var data []string
	sc := bufio.NewScanner(resp.Body)
	sc.Buffer(nil, 1<<20)
	event := ""
	for sc.Scan() {
		switch line := sc.Text(); {
		case strings.HasPrefix(line, "event: "):
			event = strings.TrimPrefix(line, "event: ")
		case strings.HasPrefix(line, "data: "):
			if event != "updates" {
				t.Fatalf("data for event %q", event)
			}
			data = append(data, strings.TrimPrefix(line, "data: "))
		}
	}
	if err := sc.Err(); err != nil {
		t.Fatal(err)
	}
	return data
}

func TestSSEStreamsHistoryThenLive(t *testing.T) {
	batches := [][]json.RawMessage{
		{run.Progress(1, 1)},
		{run.Progress(2, 2), run.Metrics(nil)},
		{run.Done(engine.RunSummary{Seed: "000000000000002a"})},
	}
	l := liveServer(t, func(o *Options) {
		o.Run = func(ctx context.Context, req []byte, pub run.Publisher) error {
			for i, b := range batches {
				if i > 0 {
					time.Sleep(50 * time.Millisecond)
				}
				pub(b)
			}
			return nil
		}
	})
	id := l.startRun(t)
	want := make([]string, len(batches))
	for i, b := range batches {
		j, _ := json.Marshal(b)
		want[i] = string(j)
	}
	early := l.events(t, id) // returns only once the stream ended after done
	late := l.events(t, id)
	for name, got := range map[string][]string{"early": early, "late": late} {
		if strings.Join(got, "\n") != strings.Join(want, "\n") {
			t.Errorf("%s subscriber got\n%s\nwant\n%s", name, strings.Join(got, "\n"), strings.Join(want, "\n"))
		}
	}
	if code, _ := l.call(t, http.MethodGet, "/api/runs/nope/events", ""); code != http.StatusNotFound {
		t.Fatalf("unknown run: %d", code)
	}
}

func TestRunWithoutResultEndsWithError(t *testing.T) {
	l := liveServer(t, func(o *Options) {
		o.Run = func(context.Context, []byte, run.Publisher) error {
			return io.ErrUnexpectedEOF
		}
	})
	got := l.events(t, l.startRun(t))
	if len(got) != 1 || !strings.Contains(got[0], `"type":"error"`) || !strings.Contains(got[0], io.ErrUnexpectedEOF.Error()) {
		t.Fatalf("events: %v", got)
	}
}

func TestOneRunAtATime(t *testing.T) {
	release := make(chan struct{})
	reqs := make(chan []byte, 2)
	l := liveServer(t, func(o *Options) {
		o.Run = func(ctx context.Context, req []byte, pub run.Publisher) error {
			reqs <- req
			select {
			case <-release:
				pub([]json.RawMessage{run.Done(engine.RunSummary{})})
				time.Sleep(100 * time.Millisecond) // saving the run file: done must not show before the run is over
				return nil
			case <-ctx.Done():
				pub([]json.RawMessage{run.Error("cancelled")})
				return ctx.Err()
			}
		}
	})
	id := l.startRun(t)
	if code, body := l.call(t, http.MethodPost, "/api/runs", `{"request":`+request(testDesign)+`}`); code != http.StatusConflict {
		t.Fatalf("second run: %d %s", code, body)
	}
	var req engine.RunRequest
	if got := <-reqs; json.Unmarshal(got, &req) != nil || req.Seed != "000000000000002a" {
		t.Fatalf("run got request %s", got)
	}
	// A client that sees done starts the next run at once, while the stream is still open.
	stream := l.do(t, http.MethodGet, "/api/runs/"+id+"/events", "")
	defer func() { _ = stream.Body.Close() }()
	release <- struct{}{}
	sc := bufio.NewScanner(stream.Body)
	for sc.Scan() && !strings.Contains(sc.Text(), `"type":"done"`) {
	}
	id = l.startRun(t)
	<-reqs
	if code, _ := l.call(t, http.MethodPost, "/api/runs/"+id+"/cancel", ""); code != http.StatusAccepted {
		t.Fatalf("cancel: %d", code)
	}
	if got := l.events(t, id); len(got) != 1 || !strings.Contains(got[0], "cancelled") {
		t.Fatalf("events after cancel: %v", got)
	}
	if code, _ := l.call(t, http.MethodPost, "/api/runs/nope/cancel", ""); code != http.StatusNotFound {
		t.Fatalf("cancel of an unknown run: %d", code)
	}
}

func TestRunBodyLimits(t *testing.T) {
	h := newHandler(t, nil)
	huge := `{"request":` + request(`{"pad":"`+strings.Repeat("x", 1<<20)+`"}`) + `}`
	cases := map[string]struct {
		body string
		want int
	}{
		"over 1 MiB":            {huge, http.StatusRequestEntityTooLarge},
		"unknown field":         {`{"request":` + request(testDesign) + `,"nope":1}`, http.StatusBadRequest},
		"unknown request field": {`{"request":` + strings.Replace(request(testDesign), `"sim"`, `"nope":1,"sim"`, 1) + `}`, http.StatusBadRequest},
		"trailing data":         {`{"request":` + request(testDesign) + `} {}`, http.StatusBadRequest},
		"no design":             {`{"request":` + request(`null`) + `}`, http.StatusBadRequest},
		"other design":          {`{"request":` + request(`{"boxes":[],"links":[]}`) + `}`, http.StatusConflict},
	}
	for name, tc := range cases {
		if got := serve(h, newReq(t, http.MethodPost, "/api/runs", tc.body)).Code; got != tc.want {
			t.Errorf("%s: %d, want %d", name, got, tc.want)
		}
	}
	noStack := newHandler(t, func(o *Options) {
		o.Stack = func(context.Context) (*StackView, error) { return nil, nil }
	})
	if got := serve(noStack, newReq(t, http.MethodPost, "/api/runs", `{"request":`+request(testDesign)+`}`)).Code; got != http.StatusConflict {
		t.Fatalf("no stack: %d", got)
	}
}

func TestRunBodyRejectsFaultsField(t *testing.T) {
	h := newHandler(t, func(o *Options) {
		o.Run = func(context.Context, []byte, run.Publisher) error {
			t.Error("Run called for a request with a top-level faults field")
			return nil
		}
	})
	body := `{"request":` + request(testDesign) + `,"faults":[]}`
	w := serve(h, newReq(t, http.MethodPost, "/api/runs", body))
	if w.Code != http.StatusBadRequest || !strings.Contains(w.Body.String(), `unknown field "faults"`) {
		t.Fatalf("status %d: %s", w.Code, w.Body.String())
	}
}

func TestRunFileDownload(t *testing.T) {
	home := t.TempDir()
	rf := engine.RunFile{SchemaVersion: 1, Mode: "real", Request: engine.RunRequest{Seed: "000000000000002a"},
		Summary: engine.RunSummary{SimSummary: json.RawMessage(`{"checks":[{"id":"oversold","status":"fail"}]}`)}}
	id, err := run.Save(home, rf, nil, "01-naive-rmw")
	if err != nil {
		t.Fatal(err)
	}
	h := newHandler(t, func(o *Options) {
		o.Runs = func() ([]run.Meta, error) { return run.List(home) }
		o.OpenRun = func(id string) ([]byte, error) { return run.Open(home, id) }
	})
	w := serve(h, newReq(t, http.MethodGet, "/api/runs/"+id+"/file", ""))
	if w.Code != http.StatusOK || w.Header().Get("Content-Type") != "application/gzip" ||
		w.Header().Get("Content-Disposition") != `attachment; filename="`+id+`.failcraft-run.json.gz"` {
		t.Fatalf("%d %v", w.Code, w.Header())
	}
	zr, err := gzip.NewReader(w.Body)
	if err != nil {
		t.Fatal(err)
	}
	var back engine.RunFile
	if err := json.NewDecoder(zr).Decode(&back); err != nil || back.Mode != "real" {
		t.Fatalf("run file: %v %+v", err, back)
	}
	for _, p := range []string{"/api/runs/..%2Fx/file", "/api/runs/20990101T000000Z-x-0000000000000000/file"} {
		if w := serve(h, newReq(t, http.MethodGet, p, "")); w.Code != http.StatusNotFound {
			t.Errorf("%s: %d", p, w.Code)
		}
	}
	w = serve(h, newReq(t, http.MethodGet, "/api/runs", ""))
	var list []struct {
		ID     string            `json:"id"`
		Design string            `json:"design"`
		Checks map[string]string `json:"checks"`
	}
	if err := json.Unmarshal(w.Body.Bytes(), &list); err != nil || len(list) != 1 || list[0].ID != id || list[0].Checks["oversold"] != "fail" {
		t.Fatalf("runs: %s", w.Body)
	}
	empty := serve(newHandler(t, nil), newReq(t, http.MethodGet, "/api/runs", ""))
	if strings.TrimSpace(empty.Body.String()) != "[]" {
		t.Fatalf("no runs: %q", empty.Body)
	}
}

func TestDevUIMustBeLoopback(t *testing.T) {
	for _, raw := range []string{"http://example.com", "https://127.0.0.1:3000", "http://10.0.0.1:3000"} {
		o := testOptions(testPort)
		o.Static, o.DevUI = nil, mustURL(t, raw)
		if _, err := New(o); err == nil {
			t.Errorf("%s: no error", raw)
		}
	}
	o := testOptions(testPort)
	o.DevUI = mustURL(t, "http://127.0.0.1:3000")
	if _, err := New(o); err == nil {
		t.Error("Static and DevUI together: no error")
	}
	o.Static, o.DevUI = nil, nil
	if _, err := New(o); err == nil {
		t.Error("neither Static nor DevUI: no error")
	}

	upstream := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		w.Header().Set("Access-Control-Allow-Origin", "*")
		_, _ = io.WriteString(w, "upstream")
	}))
	defer upstream.Close()
	h := newHandler(t, func(o *Options) { o.Static, o.DevUI = nil, mustURL(t, upstream.URL) })
	w := serve(h, newReq(t, http.MethodGet, "/", ""))
	if w.Code != http.StatusOK || w.Body.String() != "upstream" || w.Header().Get("Access-Control-Allow-Origin") != "" {
		t.Fatalf("/: %d %q %v", w.Code, w.Body, w.Header())
	}
	w = serve(h, newReq(t, http.MethodGet, "/api/session", ""))
	if w.Code != http.StatusOK || !bytes.Contains(w.Body.Bytes(), []byte(`"csrf"`)) {
		t.Fatalf("/api/session went upstream: %d %q", w.Code, w.Body)
	}
}

func mustURL(t *testing.T, raw string) *url.URL {
	t.Helper()
	u, err := url.Parse(raw)
	if err != nil {
		t.Fatal(err)
	}
	return u
}

func TestNewSecret(t *testing.T) {
	a, err := NewSecret()
	if err != nil {
		t.Fatal(err)
	}
	b, _ := NewSecret()
	if len(a) != 43 || a == b || strings.ContainsAny(a, "+/=") {
		t.Fatalf("secrets %q %q", a, b)
	}
}

func TestCheckDevUIAcceptsOnlyLoopbackHTTP(t *testing.T) {
	for raw, ok := range map[string]bool{
		"http://127.0.0.1:3000": true, "http://localhost:3000": true, "http://[::1]:3000": true,
		"http://evil.com": false, "https://127.0.0.1:3000": false, "http://127.0.0.1@evil.com": false,
		"http://127.0.0.1.evil.com": false, "javascript:alert(1)": false, "file:///etc/passwd": false,
	} {
		u, err := url.Parse(raw)
		if err != nil {
			t.Fatal(err)
		}
		if got := CheckDevUI(u) == nil; got != ok {
			t.Errorf("CheckDevUI(%q) accepted = %v, want %v", raw, got, ok)
		}
	}
}
