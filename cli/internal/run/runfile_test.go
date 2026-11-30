package run

import (
	"bytes"
	"compress/gzip"
	"encoding/json"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"testing"
	"time"

	"github.com/chinmay29hub/failcraft/cli/internal/engine"
)

func sampleRunFile() engine.RunFile {
	sim := `{"checks":[{"id":"oversold","status":"fail","value":2,"witnesses":[]},{"id":"undersold","status":"warn","value":1,"witnesses":[],"estimate":true}],"witness_events":[],"skus":[],"latency":{"count":0,"p50_ns":0,"p95_ns":0,"p99_ns":0,"max_ns":0}}`
	return engine.RunFile{
		SchemaVersion: 1, Mode: "real",
		Request: engine.RunRequest{SchemaVersion: 1, Sim: "flashsale", Engine: "exact", Seed: "000000000000002a", DurationMS: 10, Params: json.RawMessage(`{}`)},
		Summary: engine.RunSummary{Sim: "flashsale", Seed: "000000000000002a", SimSummary: json.RawMessage(sim)},
		Buckets: []engine.BucketSnapshot{{StartNs: 0, EndNs: 100, Counters: map[string]uint64{"a": 1}, Gauges: map[string]float64{}, Histograms: map[string]engine.HistSummary{}}},
	}
}

func TestRunFileRoundTrip(t *testing.T) {
	home := t.TempDir()
	rf := sampleRunFile()
	ledger := []engine.LedgerEntry{{Req: 1, Key: "b0-i0", Kind: "first", Outcome: "ok", Status: 200}, {Req: 2, Key: "b1-i0", Kind: "first", Outcome: "sold_out", Status: 409}}
	id, err := Save(home, rf, ledger, "01-naive-rmw")
	if err != nil {
		t.Fatal(err)
	}
	if !strings.HasSuffix(id, "-01-naive-rmw-000000000000002a") {
		t.Fatalf("id = %q", id)
	}
	metas, err := List(home)
	if err != nil || len(metas) != 1 {
		t.Fatalf("List = %v, %v", metas, err)
	}
	m := metas[0]
	if m.ID != id || m.Design != "01-naive-rmw" || m.Created.IsZero() || m.Checks["oversold"] != "fail" || m.Checks["undersold"] != "warn" {
		t.Fatalf("meta = %+v", m)
	}
	gz, err := Open(home, id)
	if err != nil {
		t.Fatal(err)
	}
	zr, err := gzip.NewReader(bytes.NewReader(gz))
	if err != nil {
		t.Fatal(err)
	}
	raw, _ := io.ReadAll(zr)
	var got, want any
	wantB, _ := json.Marshal(rf)
	if json.Unmarshal(raw, &got) != nil || json.Unmarshal(wantB, &want) != nil || !reflect.DeepEqual(got, want) {
		t.Fatalf("run file differs:\n got %s\nwant %s", raw, wantB)
	}
	for _, f := range []string{"run.json.gz", "ledger.jsonl.gz"} {
		fi, err := os.Stat(filepath.Join(home, "runs", id, f))
		if err != nil || fi.Mode().Perm() != 0o600 {
			t.Errorf("%s: %v %v", f, fi, err)
		}
	}
	lf, _ := os.Open(filepath.Join(home, "runs", id, "ledger.jsonl.gz")) //nolint:gosec // test path
	defer func() { _ = lf.Close() }()
	lz, err := gzip.NewReader(lf)
	if err != nil {
		t.Fatal(err)
	}
	lines, _ := io.ReadAll(lz)
	if n := bytes.Count(lines, []byte("\n")); n != 2 {
		t.Errorf("ledger lines = %d:\n%s", n, lines)
	}
}

func TestListNewestFirstAndEmpty(t *testing.T) {
	home := t.TempDir()
	if m, err := List(home); err != nil || len(m) != 0 {
		t.Fatalf("empty home: %v %v", m, err)
	}
	for _, d := range []string{"20240101T000000Z-a-000000000000002a", "20250101T000000Z-b-000000000000002a", "junk"} {
		if err := os.MkdirAll(filepath.Join(home, "runs", d), 0o700); err != nil {
			t.Fatal(err)
		}
	}
	m, err := List(home)
	if err != nil || len(m) != 2 || m[0].Design != "b" || m[1].Design != "a" {
		t.Fatalf("List = %+v, %v", m, err)
	}
}

func TestOpenRejectsBadIDs(t *testing.T) {
	home := t.TempDir()
	secret := t.TempDir()
	if err := os.WriteFile(filepath.Join(secret, "run.json.gz"), []byte("secret"), 0o600); err != nil {
		t.Fatal(err)
	}
	if err := os.MkdirAll(filepath.Join(home, "runs"), 0o700); err != nil {
		t.Fatal(err)
	}
	link := "20240101T000000Z-x-000000000000002a"
	if err := os.Symlink(secret, filepath.Join(home, "runs", link)); err != nil {
		t.Fatal(err)
	}
	for _, id := range []string{"../x", "a/b", "", strings.Repeat("a", 200), link, "20240101T000000Z-x-000000000000002b"} {
		b, err := Open(home, id)
		if err == nil || strings.Contains(string(b), "secret") {
			t.Errorf("Open(%.30q) = %q, %v: want an error", id, b, err)
		}
	}
}

func TestIDShape(t *testing.T) {
	id := ID(time.Date(2006, 11, 2, 15, 4, 5, 0, time.UTC), "custom", "000000000000002a")
	if id != "20061102T150405Z-custom-000000000000002a" {
		t.Fatal(id)
	}
}

// Two runs that finish in the same second with the same design and seed both keep their files.
func TestSaveAddsASuffixWhenTheIDIsTaken(t *testing.T) {
	at := time.Date(2026, 11, 30, 12, 0, 0, 0, time.UTC)
	now = func() time.Time { return at }
	t.Cleanup(func() { now = time.Now })
	home := t.TempDir()
	var ids []string
	for range 3 {
		id, err := Save(home, sampleRunFile(), nil, "04-conditional-update")
		if err != nil {
			t.Fatal(err)
		}
		ids = append(ids, id)
	}
	base := "20261130T120000Z-04-conditional-update-000000000000002a"
	if want := []string{base, base + "-2", base + "-3"}; !reflect.DeepEqual(ids, want) {
		t.Fatalf("ids %v, want %v", ids, want)
	}
	metas, err := List(home)
	if err != nil || len(metas) != 3 {
		t.Fatalf("List = %v, %v", metas, err)
	}
	for _, m := range metas {
		if m.Design != "04-conditional-update" || m.Checks["oversold"] != "fail" {
			t.Errorf("meta %+v", m)
		}
	}
}

// A run whose files cannot all be written leaves nothing under its id (and no temp directory behind).
func TestSaveIsAllOrNothing(t *testing.T) {
	writeFile = func(path string, data []byte) error {
		if filepath.Base(path) == "ledger.jsonl.gz" {
			return os.ErrPermission
		}
		return writeGzip(path, data)
	}
	t.Cleanup(func() { writeFile = writeGzip })
	home := t.TempDir()
	if _, err := Save(home, sampleRunFile(), nil, "04-conditional-update"); err == nil {
		t.Fatal("Save succeeded")
	}
	entries, err := os.ReadDir(filepath.Join(home, "runs"))
	if err != nil {
		t.Fatal(err)
	}
	if len(entries) != 0 {
		t.Fatalf("left %v behind", entries)
	}
}

// A crash mid-save leaves runs/.tmp-*: List and Save remove the ones older than an hour, never a fresh one
// (another save may be writing it).
func TestStaleTempDirsAreRemoved(t *testing.T) {
	home := t.TempDir()
	runs := filepath.Join(home, runsDir)
	mk := func(name string, age time.Duration) string {
		dir := filepath.Join(runs, name)
		if err := os.MkdirAll(dir, 0o700); err != nil {
			t.Fatal(err)
		}
		old := time.Now().Add(-age)
		if err := os.Chtimes(dir, old, old); err != nil {
			t.Fatal(err)
		}
		return dir
	}
	exists := func(dir string) bool { _, err := os.Stat(dir); return err == nil }

	staleA, fresh := mk(".tmp-a", 2*time.Hour), mk(".tmp-fresh", time.Minute)
	if _, err := List(home); err != nil {
		t.Fatal(err)
	}
	if exists(staleA) || !exists(fresh) {
		t.Fatalf("after List: stale present %v, fresh present %v", exists(staleA), exists(fresh))
	}

	staleB := mk(".tmp-b", 3*time.Hour)
	if _, err := Save(home, sampleRunFile(), nil, "01-naive-rmw"); err != nil {
		t.Fatal(err)
	}
	if exists(staleB) || !exists(fresh) {
		t.Fatalf("after Save: stale present %v, fresh present %v", exists(staleB), exists(fresh))
	}
}

func metaPath(home, id string) string { return filepath.Join(home, runsDir, id, id+".meta.json") }

// With a meta file beside each run, List never opens a run.json.gz: 50 runs whose .gz are all chmod 000 are
// still listed, checks included. The meta is private, and exactly a Meta.
func TestListReadsMetasNotRuns(t *testing.T) {
	home := t.TempDir()
	rf := sampleRunFile()
	var ids []string
	for i := range 50 {
		rf.Request.Seed = fmt.Sprintf("%016x", i)
		id, err := Save(home, rf, nil, "04-conditional-update")
		if err != nil {
			t.Fatal(err)
		}
		ids = append(ids, id)
		if err := os.Chmod(filepath.Join(home, runsDir, id, "run.json.gz"), 0o000); err != nil {
			t.Fatal(err)
		}
	}
	m, err := List(home)
	if err != nil || len(m) != 50 {
		t.Fatalf("List = %d runs, %v", len(m), err)
	}
	for _, x := range m {
		if x.Checks["oversold"] != "fail" || x.Checks["undersold"] != "warn" || x.Design != "04-conditional-update" {
			t.Fatalf("meta lost: %+v", x)
		}
	}
	fi, err := os.Stat(metaPath(home, ids[0]))
	if err != nil || fi.Mode().Perm() != 0o600 {
		t.Fatalf("meta file: %v %v", fi, err)
	}
	b, _ := os.ReadFile(metaPath(home, ids[0]))
	var got Meta
	dec := json.NewDecoder(bytes.NewReader(b))
	dec.DisallowUnknownFields()
	if err := dec.Decode(&got); err != nil || got.ID != ids[0] || len(got.Checks) != 2 {
		t.Fatalf("meta = %+v, %v", got, err)
	}
}

// A run saved before the meta file existed is still listed, from its gz; a truncated meta falls back too.
func TestListFallsBackToTheRunFile(t *testing.T) {
	home := t.TempDir()
	legacy, err := Save(home, sampleRunFile(), nil, "04-conditional-update")
	if err != nil {
		t.Fatal(err)
	}
	if err := os.Remove(metaPath(home, legacy)); err != nil {
		t.Fatal(err)
	}
	rf := sampleRunFile()
	rf.Request.Seed = "00000000000000ff"
	broken, err := Save(home, rf, nil, "04-conditional-update")
	if err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(metaPath(home, broken), []byte(`{"ID":"`+broken+`","Checks":{"overs`), 0o600); err != nil {
		t.Fatal(err)
	}
	m, err := List(home)
	if err != nil || len(m) != 2 {
		t.Fatalf("List = %+v, %v", m, err)
	}
	for _, x := range m {
		if x.Checks["oversold"] != "fail" {
			t.Fatalf("%s: no checks from the gz: %+v", x.ID, x)
		}
	}
}
