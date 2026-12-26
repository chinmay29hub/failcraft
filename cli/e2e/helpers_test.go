//go:build e2e

// Package e2e is the definition-of-done suite: it drives the built failcraft binary against real containers
// and checks that every preset's key effect reproduces (spec §8.9). Run it with `make e2e-real`.
package e2e

import (
	"bufio"
	"bytes"
	"compress/gzip"
	"context"
	"crypto/rand"
	"encoding/json"
	"errors"
	"fmt"
	"maps"
	"math"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"slices"
	"strconv"
	"strings"
	"sync"
	"syscall"
	"testing"
	"time"

	"github.com/chinmay29hub/failcraft/cli/internal/engine"
	realrun "github.com/chinmay29hub/failcraft/cli/internal/run"
)

const (
	devImage  = "failcraft-services:dev"
	testdata  = "../../testdata"
	ramReport = "measured-ram.json"
)

var (
	bin     string // the failcraft binary TestMain builds
	project = "failcraft-e2e-" + strings.ToLower(rand.Text()[:12])
)

func TestMain(m *testing.M) { os.Exit(testMain(m)) }

func testMain(m *testing.M) int {
	ctx := context.Background()
	if err := exec.CommandContext(ctx, "docker", "image", "inspect", "--format", "{{.Id}}", devImage).Run(); err != nil {
		fmt.Fprintf(os.Stderr, "e2e: image %s is missing (%v): run make services-image\n", devImage, err)
		return 1
	}
	dir, err := os.MkdirTemp("", "failcraft-e2e-")
	if err != nil {
		fmt.Fprintln(os.Stderr, "e2e:", err)
		return 1
	}
	defer func() { _ = os.RemoveAll(dir) }()
	bin = filepath.Join(dir, "failcraft")
	build := exec.CommandContext(ctx, "go", "build", "-o", bin, "../cmd/failcraft") //nolint:gosec // a temp path this function made
	build.Stdout, build.Stderr = os.Stderr, os.Stderr
	if err := build.Run(); err != nil {
		fmt.Fprintln(os.Stderr, "e2e: go build:", err)
		return 1
	}
	if os.Getenv("FAILCRAFT_MEASURE") == "1" {
		stop := measureRAM()
		defer stop()
	}
	return m.Run()
}

// homes holds each test's FAILCRAFT_HOME, so a test that brings several designs up keeps one stack state.
var (
	homesMu sync.Mutex
	homes   = map[*testing.T]string{}
)

func home(t *testing.T) string {
	t.Helper()
	homesMu.Lock()
	defer homesMu.Unlock()
	if h, ok := homes[t]; ok {
		return h
	}
	h := t.TempDir()
	homes[t] = h
	t.Cleanup(func() {
		down(t)
		homesMu.Lock()
		delete(homes, t)
		homesMu.Unlock()
	})
	return h
}

// fc runs the binary with the test's home and project and returns stdout; a non-zero exit fails the test.
func fc(t *testing.T, args ...string) []byte {
	t.Helper()
	ctx, cancel := context.WithTimeout(context.WithoutCancel(t.Context()), 10*time.Minute)
	defer cancel()
	cmd := exec.CommandContext(ctx, bin, args...) //nolint:gosec // the binary this suite built
	cmd.Env = append(os.Environ(), "FAILCRAFT_HOME="+home(t), "FAILCRAFT_PROJECT="+project)
	var out, errOut bytes.Buffer
	cmd.Stdout, cmd.Stderr = &out, &errOut
	err := cmd.Run()
	recordCLI(cmd.ProcessState)
	if err != nil {
		t.Fatalf("failcraft %s: %v\nstdout:\n%.2000s\nstderr (tail):\n%s", strings.Join(args, " "), err, out.String(), tail(errOut.String(), 4000))
	}
	return out.Bytes()
}

func tail(s string, n int) string {
	if len(s) > n {
		return "…" + s[len(s)-n:]
	}
	return s
}

func writeTemp(t *testing.T, name string, b []byte) string {
	t.Helper()
	p := filepath.Join(t.TempDir(), name)
	if err := os.WriteFile(p, b, 0o600); err != nil {
		t.Fatal(err)
	}
	return p
}

// up brings a design up; the stack is torn down, data included, when the test ends.
func up(t *testing.T, designJSON []byte) {
	t.Helper()
	fc(t, "up", "flashsale", "--design", writeTemp(t, "design.json", designJSON), "--yes", "--no-ui")
}

// down removes the stack and its data.
func down(t *testing.T) {
	t.Helper()
	cmd := exec.CommandContext(context.Background(), bin, "down", "--purge", "--yes") //nolint:gosec // the binary this suite built
	cmd.Env = append(os.Environ(), "FAILCRAFT_HOME="+homes[t], "FAILCRAFT_PROJECT="+project)
	if out, err := cmd.CombinedOutput(); err != nil {
		t.Errorf("failcraft down: %v\n%s", err, out)
	}
}

// runReal runs a scenario on the stack that is up and returns the run file and the request ledger.
func runReal(t *testing.T, scenarioJSON []byte, seed string, extra ...string) (engine.RunFile, []engine.LedgerEntry) {
	t.Helper()
	// A busy laptop or CI runner wakes a send timer more than the default 50 ms late now and then (measured
	// 51-64 ms); the ledger still holds every request and latency counts from the intended send time.
	args := append([]string{"run", "--scenario", writeTemp(t, "scenario.json", scenarioJSON), "--seed", seed, "--json", "--max-lag", "500ms"}, extra...)
	if profile := os.Getenv("FAILCRAFT_PROFILE"); profile != "" {
		args = append(args, "--profile", profile)
	}
	out := fc(t, args...)
	var rf engine.RunFile
	if err := json.Unmarshal(out, &rf); err != nil {
		t.Fatalf("stdout is not a run file: %v\n%.500s", err, out)
	}
	if !slices.ContainsFunc(rf.Predictions, func(p engine.Prediction) bool { return p.Engine == "exact" }) {
		t.Error("run file has no exact prediction")
	}
	if path := os.Getenv("FAILCRAFT_ACCURACY_OUT"); path != "" {
		appendAccuracy(t, path, rf)
	}
	runs, err := realrun.List(homes[t])
	if err != nil || len(runs) == 0 {
		t.Fatalf("no saved run: %v", err)
	}
	f, err := os.Open(filepath.Join(homes[t], "runs", runs[0].ID, "ledger.jsonl.gz")) //nolint:gosec // test path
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

var (
	accuracyMu    sync.Mutex
	accuracyCalls = map[string]int{}
)

func appendAccuracy(t *testing.T, path string, rf engine.RunFile) {
	t.Helper()
	checks := make(map[string]string)
	for _, check := range summary(t, rf).Checks {
		checks[check.ID] = check.Status
	}

	accuracyMu.Lock()
	defer accuracyMu.Unlock()
	accuracyCalls[t.Name()]++
	record := struct {
		Key         string              `json:"key"`
		Seed        string              `json:"seed"`
		Profile     *engine.ProfileRef  `json:"profile"`
		Predictions []engine.Prediction `json:"predictions"`
		Checks      map[string]string   `json:"checks"`
	}{
		Key:         fmt.Sprintf("%s#%d", t.Name(), accuracyCalls[t.Name()]),
		Seed:        rf.Summary.Seed,
		Profile:     rf.Profile,
		Predictions: rf.Predictions,
		Checks:      checks,
	}
	f, err := os.OpenFile(path, os.O_WRONLY|os.O_APPEND|os.O_CREATE, 0o600) //nolint:gosec // test-owned report path
	if err != nil {
		t.Fatal(err)
	}
	writeErr := json.NewEncoder(f).Encode(record)
	if err := errors.Join(writeErr, f.Close()); err != nil {
		t.Fatal(err)
	}
}

type checkResult struct {
	ID        string     `json:"id"`
	Status    string     `json:"status"`
	Value     float64    `json:"value"`
	Witnesses [][]uint64 `json:"witnesses"`
	Estimate  bool       `json:"estimate"`
}

type witnessEvent struct {
	ID   uint64 `json:"id"`
	Kind struct {
		Type  string `json:"type"`
		Value int64  `json:"value"`
	} `json:"kind"`
}

type simSummary struct {
	Checks        []checkResult  `json:"checks"`
	WitnessEvents []witnessEvent `json:"witness_events"`
}

func summary(t *testing.T, rf engine.RunFile) simSummary {
	t.Helper()
	var s simSummary
	if err := json.Unmarshal(rf.Summary.SimSummary, &s); err != nil {
		t.Fatalf("sim_summary: %v", err)
	}
	return s
}

// check returns the run's check with this id; a missing check fails the test.
func check(t *testing.T, rf engine.RunFile, id string) checkResult {
	t.Helper()
	for _, c := range summary(t, rf).Checks {
		if c.ID == id {
			return c
		}
	}
	t.Fatalf("the run has no %s check", id)
	return checkResult{}
}

// sumCounter sums a counter over the run's buckets. A bare name (no labels) sums every label set of it.
func sumCounter(rf engine.RunFile, id string) uint64 {
	var n uint64
	for _, b := range rf.Buckets {
		for k, v := range b.Counters {
			if k == id || (!strings.Contains(id, "{") && strings.HasPrefix(k, id+"{")) {
				n += v
			}
		}
	}
	return n
}

func maxGauge(rf engine.RunFile, id string) (float64, bool) {
	var peak float64
	var found bool
	for _, b := range rf.Buckets {
		if value, ok := b.Gauges[id]; ok && (!found || value > peak) {
			peak, found = value, true
		}
	}
	return peak, found
}

// meanActiveGauge is the mean of a gauge over the buckets where it is above zero: a sustained level, which one
// sampled spike cannot move.
func meanActiveGauge(rf engine.RunFile, id string) float64 {
	var sum float64
	var n int
	for _, b := range rf.Buckets {
		if v := b.Gauges[id]; v > 0 {
			sum += v
			n++
		}
	}
	if n == 0 {
		return 0
	}
	return sum / float64(n)
}

func lastGauge(rf engine.RunFile, id string) (float64, bool) {
	for i := len(rf.Buckets) - 1; i >= 0; i-- {
		if value, ok := rf.Buckets[i].Gauges[id]; ok {
			return value, true
		}
	}
	return 0, false
}

// goodput is confirmed orders per second over the time the run took to confirm them.
func goodput(ledger []engine.LedgerEntry) float64 {
	var ok, lastDone uint64
	firstSent := uint64(math.MaxUint64)
	for _, e := range ledger {
		firstSent = min(firstSent, e.SentNs)
		if e.Outcome == engine.OutcomeOK {
			ok++
			lastDone = max(lastDone, e.DoneNs)
		}
	}
	if ok == 0 || lastDone <= firstSent {
		return 0
	}
	return float64(ok) / float64(lastDone-firstSent) * 1e9
}

func readTestdata(t *testing.T, rel string) []byte {
	t.Helper()
	b, err := os.ReadFile(filepath.Join(testdata, filepath.FromSlash(rel))) //nolint:gosec // repo test data
	if err != nil {
		t.Fatal(err)
	}
	return b
}

// preset reads presets/0n-*.json.
func preset(t *testing.T, n int) []byte {
	t.Helper()
	m, err := filepath.Glob(filepath.Join(testdata, "flashsale", "presets", fmt.Sprintf("%02d-*.json", n)))
	if err != nil || len(m) != 1 {
		t.Fatalf("preset %d: %v %v", n, m, err)
	}
	b, err := os.ReadFile(m[0]) //nolint:gosec // repo test data
	if err != nil {
		t.Fatal(err)
	}
	return b
}

func defaultScenario(t *testing.T) []byte {
	return readTestdata(t, "flashsale/scenarios/alibaba-2012-mini.json")
}

// patch sets values at JSON pointers (RFC 6901) of a document.
func patch(t *testing.T, doc []byte, set map[string]any) []byte {
	t.Helper()
	dec := json.NewDecoder(bytes.NewReader(doc))
	dec.UseNumber()
	var root any
	if err := dec.Decode(&root); err != nil {
		t.Fatal(err)
	}
	for _, ptr := range slices.Sorted(maps.Keys(set)) {
		if err := setPointer(root, ptr, set[ptr]); err != nil {
			t.Fatalf("patch %s: %v", ptr, err)
		}
	}
	b, err := json.Marshal(root)
	if err != nil {
		t.Fatal(err)
	}
	return b
}

func setPointer(root any, ptr string, v any) error {
	if !strings.HasPrefix(ptr, "/") {
		return fmt.Errorf("%q is not a JSON pointer", ptr)
	}
	parts := strings.Split(ptr[1:], "/")
	node := root
	for i, p := range parts {
		p = strings.ReplaceAll(strings.ReplaceAll(p, "~1", "/"), "~0", "~")
		last := i == len(parts)-1
		switch n := node.(type) {
		case map[string]any:
			if last {
				n[p] = v
				return nil
			}
			next, ok := n[p]
			if !ok {
				return fmt.Errorf("no key %q", p)
			}
			node = next
		case []any:
			idx, err := strconv.Atoi(p)
			if err != nil || idx < 0 || idx >= len(n) {
				return fmt.Errorf("no index %q", p)
			}
			if last {
				n[idx] = v
				return nil
			}
			node = n[idx]
		default:
			return fmt.Errorf("%q is inside a scalar", p)
		}
	}
	return nil
}

// conformanceCase is one case of testdata/conformance/flashsale.json (P2a's format), resolved: the case's
// scenario, seed and duration override the file's, and the design is the preset with the patch applied.
type conformanceCase struct {
	Name       string
	Design     []byte
	Scenario   []byte
	Seed       string
	DurationMS uint64
	Expect     struct {
		Checks              map[string]string `json:"checks"`
		CountersGT0         []string          `json:"counters_gt0"`
		LostUpdateWitnesses bool              `json:"lost_update_witnesses"`
	}
}

func loadConformance(t *testing.T) []conformanceCase {
	t.Helper()
	return loadConformanceFile(t, "conformance/flashsale.json")
}

func loadConformanceFile(t *testing.T, path string) []conformanceCase {
	t.Helper()
	var file struct {
		Version    int    `json:"version"`
		Seed       string `json:"seed"`
		DurationMS uint64 `json:"duration_ms"`
		Scenario   string `json:"scenario"`
		Cases      []struct {
			Name       string         `json:"name"`
			Preset     string         `json:"preset"`
			Scenario   string         `json:"scenario"`
			Seed       string         `json:"seed"`
			DurationMS uint64         `json:"duration_ms"`
			Patch      map[string]any `json:"patch"`
			Expect     json.RawMessage
		} `json:"cases"`
	}
	dec := json.NewDecoder(bytes.NewReader(readTestdata(t, path)))
	dec.DisallowUnknownFields()
	if err := dec.Decode(&file); err != nil {
		t.Fatalf("conformance file: %v", err)
	}
	if file.Version != 1 || len(file.Cases) == 0 {
		t.Fatalf("conformance file: version %d with %d cases", file.Version, len(file.Cases))
	}
	var out []conformanceCase
	for _, c := range file.Cases {
		r := conformanceCase{Name: c.Name, Seed: firstSet(c.Seed, file.Seed), DurationMS: firstSet(c.DurationMS, file.DurationMS)}
		r.Design = patch(t, readTestdata(t, c.Preset), c.Patch)
		r.Scenario = readTestdata(t, firstSet(c.Scenario, file.Scenario))
		ed := json.NewDecoder(bytes.NewReader(c.Expect))
		ed.DisallowUnknownFields()
		if err := ed.Decode(&r.Expect); err != nil {
			t.Fatalf("case %s: expect: %v", c.Name, err)
		}
		out = append(out, r)
	}
	return out
}

// firstSet returns the first non-zero value.
func firstSet[T comparable](vs ...T) T {
	var zero T
	for _, v := range vs {
		if v != zero {
			return v
		}
	}
	return zero
}

// RAM measurement (FAILCRAFT_MEASURE=1): peak MiB per container kind, sampled every second, and the CLI's
// peak RSS.
var (
	ramMu   sync.Mutex
	peakMiB = map[string]float64{}
)

func recordCLI(ps *os.ProcessState) {
	if ps == nil {
		return
	}
	ru, ok := ps.SysUsage().(*syscall.Rusage)
	if !ok {
		return
	}
	mib := float64(ru.Maxrss) / (1 << 10) // Linux reports KiB
	if runtime.GOOS == "darwin" {
		mib = float64(ru.Maxrss) / (1 << 20) // macOS reports bytes
	}
	ramMu.Lock()
	peakMiB["cli"] = max(peakMiB["cli"], mib)
	ramMu.Unlock()
}

func measureRAM() (stop func()) {
	ctx, cancel := context.WithCancel(context.Background())
	var wg sync.WaitGroup
	wg.Go(func() {
		tk := time.NewTicker(time.Second)
		defer tk.Stop()
		for {
			sampleRAM(ctx)
			select {
			case <-ctx.Done():
				return
			case <-tk.C:
			}
		}
	})
	return func() {
		cancel()
		wg.Wait()
		ramMu.Lock()
		defer ramMu.Unlock()
		out := map[string]int{}
		for k, v := range peakMiB {
			out[k] = int(math.Ceil(v))
		}
		b, _ := json.MarshalIndent(map[string]any{"measured_at": time.Now().UTC().Format(time.RFC3339), "peak_mib": out}, "", "  ")
		path := firstSet(os.Getenv("FAILCRAFT_RAM_OUT"), ramReport)
		if err := os.WriteFile(path, append(b, '\n'), 0o600); err != nil { //nolint:gosec // caller-selected report path in the test harness
			fmt.Fprintln(os.Stderr, "e2e: write", path, err)
		}
	}
}

// sampleRAM records the memory of every container of the e2e project under its dev.failcraft.kind label.
func sampleRAM(ctx context.Context) {
	ps, err := exec.CommandContext(ctx, "docker", "ps", "--filter", "label=com.docker.compose.project="+project, //nolint:gosec // package-generated test project name
		"--format", `{{.Names}}	{{.Label "dev.failcraft.kind"}}`).Output()
	if err != nil {
		return
	}
	kinds := map[string]string{}
	for line := range strings.SplitSeq(strings.TrimSpace(string(ps)), "\n") {
		if name, kind, ok := strings.Cut(line, "\t"); ok && kind != "" {
			kinds[name] = kind
		}
	}
	if len(kinds) == 0 {
		return
	}
	args := append([]string{"stats", "--no-stream", "--format", "{{json .}}"}, slices.Sorted(maps.Keys(kinds))...)
	stats, err := exec.CommandContext(ctx, "docker", args...).Output() //nolint:gosec // container names from docker ps
	if err != nil {
		return // a container stopped between ps and stats
	}
	ramMu.Lock()
	defer ramMu.Unlock()
	for line := range strings.SplitSeq(strings.TrimSpace(string(stats)), "\n") {
		var s struct{ Name, MemUsage string }
		if json.Unmarshal([]byte(line), &s) != nil {
			continue
		}
		if mib, ok := usedMiB(s.MemUsage); ok && kinds[s.Name] != "" {
			peakMiB[kinds[s.Name]] = max(peakMiB[kinds[s.Name]], mib)
		}
	}
}

// usedMiB reads the used part of docker stats' "12.5MiB / 7.8GiB".
func usedMiB(usage string) (float64, bool) {
	used, _, _ := strings.Cut(usage, "/")
	used = strings.TrimSpace(used)
	i := strings.IndexFunc(used, func(r rune) bool { return r != '.' && (r < '0' || r > '9') })
	if i <= 0 {
		return 0, false
	}
	v, err := strconv.ParseFloat(used[:i], 64)
	mult, ok := map[string]float64{"B": 1.0 / (1 << 20), "KiB": 1.0 / (1 << 10), "MiB": 1, "GiB": 1 << 10}[used[i:]]
	return v * mult, err == nil && ok
}
