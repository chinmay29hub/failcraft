package main

import (
	"encoding/json"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/chinmay29hub/failcraft/cli/internal/assets"
	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

func TestBrowserArgv(t *testing.T) {
	const u = "http://127.0.0.1:1/lab/real/?token=t"
	for goos, want := range map[string][]string{
		"darwin":  {"open", u},
		"linux":   {"xdg-open", u},
		"windows": {"rundll32", "url.dll,FileProtocolHandler", u},
	} {
		if got := browserArgv(goos, u); !slices.Equal(got, want) {
			t.Errorf("%s: %q, want %q", goos, got, want)
		}
	}
}

func TestUINeedsStack(t *testing.T) {
	e := newLifeEnv(t)
	if code := run([]string{"ui", "--no-open"}, e.a); code != 1 || !strings.Contains(e.errOut.String(), "failcraft up flashsale") {
		t.Fatalf("exit %d, stderr: %s", code, e.errOut)
	}
	if code := run([]string{"ui", "nope", "--no-open"}, e.a); code != 1 {
		t.Fatalf("unknown sim: exit %d", code)
	}
}

// The session's stack lists every rendered service with its Compose state, and a default request on the stack's design.
func TestStackViewJoinsServicesWithCompose(t *testing.T) {
	e := newLifeEnv(t)
	if v, err := e.a.stackView(t.Context(), flashsale.SimID); err != nil || v != nil {
		t.Fatalf("no state: %+v %v", v, err)
	}
	simFS, err := assets.Sim(flashsale.SimID)
	if err != nil {
		t.Fatal(err)
	}
	id, raw, err := flashsale.ResolveDesign(simFS, "1")
	if err != nil {
		t.Fatal(err)
	}
	if err := stack.SaveState(e.home, stack.State{Sim: flashsale.SimID, DesignID: id, Project: "failcraft-flashsale", Design: raw,
		Secrets: stack.Secrets{PGSuper: strings.Repeat("a", 32), PGApp: strings.Repeat("b", 32)}, CreatedAt: time.Now()}); err != nil {
		t.Fatal(err)
	}
	v, err := e.a.stackView(t.Context(), flashsale.SimID)
	if err != nil || v == nil {
		t.Fatalf("%+v %v", v, err)
	}
	if v.DesignID != "01-naive-rmw" || v.Project != "failcraft-flashsale" || v.Sim != flashsale.SimID {
		t.Fatalf("view: %+v", v)
	}
	byName := map[string][2]string{}
	for _, s := range v.Services {
		byName[s.Name] = [2]string{s.State, s.Health}
		if s.Name == "pg" && (s.Box != "pg" || s.Kind != "postgres") {
			t.Errorf("pg: %+v", s)
		}
	}
	if byName["pg"] != [2]string{"running", "healthy"} || byName["lb"] != [2]string{"running", "starting"} {
		t.Fatalf("states: %v", byName)
	}
	if st, ok := byName[flashsale.ToxiproxyService]; !ok || st[0] != "missing" {
		t.Fatalf("toxiproxy: %v %v", st, ok)
	}
	var req struct {
		Params struct{ Design json.RawMessage } `json:"params"`
	}
	if err := json.Unmarshal(v.DefaultRequest, &req); err != nil || !jsonEqual(req.Params.Design, raw) {
		t.Fatalf("default request: %v %s", err, v.DefaultRequest)
	}
}

func jsonEqual(a, b []byte) bool {
	var x, y any
	if json.Unmarshal(a, &x) != nil || json.Unmarshal(b, &y) != nil {
		return false
	}
	xa, _ := json.Marshal(x)
	ya, _ := json.Marshal(y)
	return string(xa) == string(ya)
}
