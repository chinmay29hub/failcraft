//go:build k8s

// Owner-only live suite for presets 1-4 on failcraft's own kind cluster (spec §8.9, §8.7). Automation never runs it
// (rulings P8-4, P8-5): every test starts with k8sit.Setup(t), which skips unless FAILCRAFT_K8S_IT=1 and the run
// is not automated. Run it with `make k8s-it` from your own terminal.
//
// The helpers here carry a k8s prefix: this file shares package e2e with the Docker suite, and lint compiles
// both together.
package e2e

import (
	"bufio"
	"bytes"
	"compress/gzip"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"

	metav1 "k8s.io/apimachinery/pkg/apis/meta/v1"

	"github.com/chinmay29hub/failcraft/cli/internal/engine"
	"github.com/chinmay29hub/failcraft/cli/internal/kube"
	"github.com/chinmay29hub/failcraft/cli/internal/kube/k8sit"
	"github.com/chinmay29hub/failcraft/cli/internal/kube/kind"
	realrun "github.com/chinmay29hub/failcraft/cli/internal/run"
	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

const (
	k8sSim  = "flashsale"
	k8sSeed = "000000000000002a"
)

// k8sStack is one test's binary plus its isolated environment (Setup's temp FAILCRAFT_HOME and cluster name).
type k8sStack struct {
	k8sit.Env
	bin string
}

// k8sStart isolates the test, builds the failcraft binary and registers `down --purge` for its end.
// The build runs after Setup moved HOME, so it gets the real HOME back (Go's caches live there).
func k8sStart(t *testing.T) *k8sStack {
	t.Helper()
	realHome, err := os.UserHomeDir()
	if err != nil {
		t.Fatal(err)
	}
	env := k8sit.Setup(t)
	s := &k8sStack{Env: env, bin: filepath.Join(t.TempDir(), "failcraft")}
	build := exec.CommandContext(t.Context(), "go", "build", "-o", s.bin, "../cmd/failcraft") //nolint:gosec // a temp path this function made
	build.Env = append(os.Environ(), "HOME="+realHome)
	if out, err := build.CombinedOutput(); err != nil {
		t.Fatalf("go build: %v\n%s", err, out)
	}
	t.Cleanup(func() { // runs before Setup's cleanup, which deletes the cluster if this fails to
		if _, err := stack.LoadState(s.Home, k8sSim); errors.Is(err, stack.ErrNoStack) {
			return // the test already purged
		}
		if _, errOut, err := s.exec(context.WithoutCancel(t.Context()), "down", "--purge", "--yes"); err != nil {
			t.Errorf("failcraft down --purge: %v\n%s", err, tailK8s(errOut, 2000))
		}
	})
	return s
}

// exec runs the binary in the test's environment (Setup's FAILCRAFT_HOME, poison KUBECONFIG) with
// FAILCRAFT_PROJECT set to the test's cluster.
func (s *k8sStack) exec(ctx context.Context, args ...string) (stdout, stderr string, err error) {
	ctx, cancel := context.WithTimeout(ctx, 30*time.Minute)
	defer cancel()
	cmd := exec.CommandContext(ctx, s.bin, args...) //nolint:gosec // the binary this test built
	cmd.Env = append(os.Environ(), "FAILCRAFT_PROJECT="+s.Cluster)
	var out, errOut bytes.Buffer
	cmd.Stdout, cmd.Stderr = &out, &errOut
	err = cmd.Run()
	return out.String(), errOut.String(), err
}

func (s *k8sStack) fc(t *testing.T, args ...string) string {
	t.Helper()
	out, errOut, err := s.exec(t.Context(), args...)
	if err != nil {
		t.Fatalf("failcraft %s: %v\nstdout:\n%.2000s\nstderr (tail):\n%s", strings.Join(args, " "), err, out, tailK8s(errOut, 4000))
	}
	return out
}

func tailK8s(s string, n int) string {
	if len(s) > n {
		return "…" + s[len(s)-n:]
	}
	return s
}

func k8sTestdata(t *testing.T, rel string) []byte {
	t.Helper()
	b, err := os.ReadFile(filepath.Join("../../testdata", filepath.FromSlash(rel))) //nolint:gosec // repo test data
	if err != nil {
		t.Fatal(err)
	}
	return b
}

func k8sPreset(t *testing.T, n int) []byte {
	t.Helper()
	m, err := filepath.Glob(filepath.Join("../../testdata", "flashsale", "presets", fmt.Sprintf("%02d-*.json", n)))
	if err != nil || len(m) != 1 {
		t.Fatalf("preset %d: %v %v", n, m, err)
	}
	b, err := os.ReadFile(m[0]) //nolint:gosec // repo test data
	if err != nil {
		t.Fatal(err)
	}
	return b
}

func k8sScenario(t *testing.T) []byte {
	return k8sTestdata(t, "flashsale/scenarios/alibaba-2012-mini.json")
}

func k8sWrite(t *testing.T, name string, b []byte) string {
	t.Helper()
	p := filepath.Join(t.TempDir(), name)
	if err := os.WriteFile(p, b, 0o600); err != nil {
		t.Fatal(err)
	}
	return p
}

// upK8s brings a design up on the test's kind cluster.
func upK8s(t *testing.T, s *k8sStack, design []byte) {
	t.Helper()
	s.fc(t, "up", k8sSim, "--target", "k8s", "--design", k8sWrite(t, "design.json", design), "--yes", "--no-ui")
}

// runK8s runs a scenario on the stack that is up; it returns the run file and the request ledger.
func runK8s(t *testing.T, s *k8sStack, scenario []byte, seed string) (engine.RunFile, []engine.LedgerEntry) {
	t.Helper()
	// --max-lag as in the Docker suite: a busy machine wakes a send timer late now and then.
	out := s.fc(t, "run", "--scenario", k8sWrite(t, "scenario.json", scenario), "--seed", seed, "--json", "--max-lag", "500ms")
	var rf engine.RunFile
	if err := json.Unmarshal([]byte(out), &rf); err != nil {
		t.Fatalf("stdout is not a run file: %v\n%.500s", err, out)
	}
	runs, err := realrun.List(s.Home)
	if err != nil || len(runs) == 0 {
		t.Fatalf("no saved run: %v", err)
	}
	f, err := os.Open(filepath.Join(s.Home, "runs", runs[0].ID, "ledger.jsonl.gz")) //nolint:gosec // our temp FAILCRAFT_HOME
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = f.Close() }()
	zr, err := gzip.NewReader(f)
	if err != nil {
		t.Fatal(err)
	}
	var ledger []engine.LedgerEntry
	sc := bufio.NewScanner(zr)
	sc.Buffer(nil, 1<<20)
	for sc.Scan() {
		var e engine.LedgerEntry
		if err := json.Unmarshal(sc.Bytes(), &e); err != nil {
			t.Fatal(err)
		}
		ledger = append(ledger, e)
	}
	if err := sc.Err(); err != nil {
		t.Fatal(err)
	}
	return rf, ledger
}

type k8sCheck struct {
	ID        string     `json:"id"`
	Status    string     `json:"status"`
	Value     float64    `json:"value"`
	Witnesses [][]uint64 `json:"witnesses"`
}

type k8sWitnessEvent struct {
	ID   uint64 `json:"id"`
	Kind struct {
		Type  string `json:"type"`
		Value int64  `json:"value"`
	} `json:"kind"`
}

type k8sSummary struct {
	Checks        []k8sCheck        `json:"checks"`
	WitnessEvents []k8sWitnessEvent `json:"witness_events"`
}

func k8sSummaryOf(t *testing.T, rf engine.RunFile) k8sSummary {
	t.Helper()
	var s k8sSummary
	if err := json.Unmarshal(rf.Summary.SimSummary, &s); err != nil {
		t.Fatalf("sim_summary: %v", err)
	}
	return s
}

func k8sCheckOf(t *testing.T, rf engine.RunFile, id string) k8sCheck {
	t.Helper()
	for _, c := range k8sSummaryOf(t, rf).Checks {
		if c.ID == id {
			return c
		}
	}
	t.Fatalf("the run has no %s check", id)
	return k8sCheck{}
}

// k8sConfirmed is the distinct order ids of the ledger's confirmed orders. A double click replays the stored reply
// (preset 4 has checkout idempotency on), so two ok entries can share one order id: that is one order, counted once.
func k8sConfirmed(t *testing.T, ledger []engine.LedgerEntry) map[uint64]bool {
	t.Helper()
	ids := map[uint64]bool{}
	for _, e := range ledger {
		if e.Outcome != engine.OutcomeOK {
			continue
		}
		if e.Order == nil {
			t.Fatalf("request %d is ok with no order id", e.Req)
		}
		ids[*e.Order] = true
	}
	return ids
}

func k8sStock(t *testing.T) int {
	t.Helper()
	var sc struct {
		SKUs []struct {
			Stock int `json:"stock"`
		} `json:"skus"`
	}
	if err := json.Unmarshal(k8sScenario(t), &sc); err != nil || len(sc.SKUs) == 0 {
		t.Fatalf("scenario skus: %v", err)
	}
	return sc.SKUs[0].Stock
}

func TestK8sPreset1Oversells(t *testing.T) {
	s := k8sStart(t)
	upK8s(t, s, k8sPreset(t, 1))
	rf, _ := runK8s(t, s, k8sScenario(t), k8sSeed)
	c := k8sCheckOf(t, rf, "oversold")
	if c.Status != "fail" || c.Value <= 0 {
		t.Fatalf("oversold = %s with value %g, want fail with value > 0", c.Status, c.Value)
	}
	if len(c.Witnesses) == 0 || len(c.Witnesses[0]) != 4 {
		t.Fatalf("witnesses = %v, want a first witness of 4 events", c.Witnesses)
	}
	events := map[uint64]k8sWitnessEvent{}
	for _, e := range k8sSummaryOf(t, rf).WitnessEvents {
		events[e.ID] = e
	}
	a, b := events[c.Witnesses[0][0]], events[c.Witnesses[0][1]]
	if a.Kind.Type != "read" || b.Kind.Type != "read" || a.Kind.Value != b.Kind.Value {
		t.Fatalf("the witness starts with %+v and %+v, want two reads of the same value", a.Kind, b.Kind)
	}
}

func TestK8sPreset4NeverOversells(t *testing.T) {
	s := k8sStart(t)
	upK8s(t, s, k8sPreset(t, 4))
	rf, _ := runK8s(t, s, k8sScenario(t), k8sSeed)
	if c := k8sCheckOf(t, rf, "oversold"); c.Status != "pass" {
		t.Errorf("oversold = %s (value %g), want pass", c.Status, c.Value)
	}
}

func TestK8sGatewayEntry(t *testing.T) {
	s := k8sStart(t)
	var design struct {
		Boxes []map[string]any    `json:"boxes"`
		Links []map[string]string `json:"links"`
	}
	if err := json.Unmarshal(k8sPreset(t, 1), &design); err != nil {
		t.Fatal(err)
	}
	for _, link := range design.Links {
		if link["from"] == "buyers" && link["role"] == "http" {
			design.Links = append(design.Links, map[string]string{"from": "gw", "to": link["to"], "role": "http"})
			link["to"] = "gw"
			break
		}
	}
	design.Boxes = append(design.Boxes, map[string]any{
		"id": "gw", "kind": "gateway", "timeout_ms": 3000,
		"retry": map[string]any{"retries": 0, "per_try_timeout_ms": 0, "backoff": map[string]any{"kind": "none"}},
	})
	raw, err := json.Marshal(design)
	if err != nil {
		t.Fatal(err)
	}
	upK8s(t, s, raw)
	rf, _ := runK8s(t, s, k8sScenario(t), k8sSeed)
	if c := k8sCheckOf(t, rf, "oversold"); c.Status != "fail" || c.Value <= 0 {
		t.Fatalf("oversold check through the gateway: %+v", c)
	}
}

// Order ids restart with the reset (TRUNCATE ... RESTART IDENTITY), so "starts clean" cannot be "no id from run 1":
// it is that run 2 sells the full stock again (a run that began with run 1's orders would confirm none) and still
// never confirms more than the stock.
func TestK8sSecondRunStartsClean(t *testing.T) {
	s := k8sStart(t)
	upK8s(t, s, k8sPreset(t, 4))
	stock := k8sStock(t)
	var confirmed [2]int
	for i := range confirmed {
		_, ledger := runK8s(t, s, k8sScenario(t), k8sSeed)
		confirmed[i] = len(k8sConfirmed(t, ledger))
		if confirmed[i] > stock {
			t.Errorf("run %d confirmed %d orders, want at most the stock of %d", i+1, confirmed[i], stock)
		}
	}
	if confirmed[1] == 0 {
		t.Errorf("run 2 confirmed no orders after run 1 confirmed %d: run 1's orders were still in the database", confirmed[0])
	}
}

func TestK8sDownKeepsDataPurgeDeletesCluster(t *testing.T) {
	s := k8sStart(t)
	m := kind.New(s.Home)
	kubeconfig, err := kube.KubeconfigPath(s.Home, s.Cluster)
	if err != nil {
		t.Fatal(err)
	}
	listed := func() bool {
		ok, err := m.Exists(s.Cluster)
		if err != nil {
			t.Fatal(err)
		}
		return ok
	}

	design := k8sPreset(t, 4)
	upK8s(t, s, design)
	s.fc(t, "down", "--yes")
	if !listed() {
		t.Fatalf("down removed cluster %s, want it kept", s.Cluster)
	}
	upK8s(t, s, design) // up exits 0 only after migrate succeeded on the kept data volume

	s.fc(t, "down", "--purge", "--yes")
	if listed() {
		t.Errorf("cluster %s is still listed after down --purge", s.Cluster)
	}
	if _, err := os.Stat(kubeconfig); !errors.Is(err, os.ErrNotExist) {
		t.Errorf("kubeconfig %s still there after down --purge: %v", kubeconfig, err)
	}
	if _, err := stack.LoadState(s.Home, k8sSim); !errors.Is(err, stack.ErrNoStack) {
		t.Errorf("state after down --purge: %v, want %v", err, stack.ErrNoStack)
	}
}

func TestK8sNeverTouchesAmbientConfig(t *testing.T) {
	realHome, err := os.UserHomeDir()
	if err != nil {
		t.Fatal(err)
	}
	dotKube := filepath.Join(realHome, ".kube")
	statBefore, errBefore := os.Stat(dotKube) // metadata only
	s := k8sStart(t)
	poisonBefore, err := os.ReadFile(s.Poison) //nolint:gosec // Setup's temp file
	if err != nil {
		t.Fatal(err)
	}

	upK8s(t, s, k8sPreset(t, 4))
	runK8s(t, s, k8sScenario(t), k8sSeed)
	s.fc(t, "down", "--purge", "--yes")

	if poisonAfter, err := os.ReadFile(s.Poison); err != nil || !bytes.Equal(poisonAfter, poisonBefore) { //nolint:gosec // Setup's temp file
		t.Errorf("the poison kubeconfig changed (err %v)", err)
	}
	statAfter, errAfter := os.Stat(dotKube)
	if (errBefore == nil) != (errAfter == nil) || (errBefore == nil && (!statAfter.ModTime().Equal(statBefore.ModTime()) || statAfter.Mode() != statBefore.Mode())) {
		t.Errorf("%s changed: before %v (%v), after %v (%v)", dotKube, statBefore, errBefore, statAfter, errAfter)
	}
}

// A store pod killed between runs and one killed mid-run must not fail a run: preset 8 on NATS (a Valkey stock and
// an in-memory queue) loses both stores' data, and the run still completes with the stock sold.
func TestK8sRunSurvivesKilledStorePods(t *testing.T) {
	s := k8sStart(t)
	var design struct {
		Boxes []map[string]any `json:"boxes"`
		Links []map[string]any `json:"links"`
	}
	if err := json.Unmarshal(k8sPreset(t, 8), &design); err != nil {
		t.Fatal(err)
	}
	for _, b := range design.Boxes {
		if b["kind"] == "queue_stream" {
			b["broker"] = map[string]any{"kind": "nats", "ack_wait_ms": 2000, "max_deliver": 3, "max_ack_pending": 10}
		}
	}
	raw, err := json.Marshal(design)
	if err != nil {
		t.Fatal(err)
	}
	upK8s(t, s, raw)
	c, err := kube.Open(t.Context(), s.Home, s.Cluster, s.Cluster, kind.New(s.Home).Live)
	if err != nil {
		t.Fatal(err)
	}
	kill := func(workload string) { // also runs on a timer's goroutine: Errorf, not Fatalf
		pods, err := c.ReadyPods(t.Context(), "app.kubernetes.io/name="+workload)
		if err != nil || len(pods) == 0 {
			t.Errorf("pods of %s: %v %v", workload, pods, err)
			return
		}
		if err := c.Client.CoreV1().Pods(c.Namespace).Delete(t.Context(), pods[0], metav1.DeleteOptions{GracePeriodSeconds: new(int64)}); err != nil {
			t.Error(err)
		}
	}
	scenario := k8sTestdata(t, "flashsale/scenarios/undersell-demo.json") // 25 units, 400 buyers over 8 s
	check := func(when string) {
		t.Helper()
		rf, ledger := runK8s(t, s, scenario, k8sSeed)
		if c := k8sCheckOf(t, rf, "oversold"); c.Status != "pass" {
			t.Errorf("%s: oversold = %s (value %g)", when, c.Status, c.Value)
		}
		if n := len(k8sConfirmed(t, ledger)); n == 0 {
			t.Errorf("%s: no order confirmed", when)
		}
	}
	check("before any kill")
	for _, store := range []string{"orders", "kv"} { // the queue, then the stock store
		kill(store)
		check("after killing " + store + " between runs")
	}
	for _, store := range []string{"orders", "kv"} {
		done := time.AfterFunc(3*time.Second, func() { kill(store) }) // mid-run: the load starts a moment after the run does
		check("killing " + store + " mid-run")
		done.Stop()
	}
}
