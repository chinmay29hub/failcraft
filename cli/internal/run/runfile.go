package run

import (
	"bytes"
	"compress/gzip"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"os"
	"path/filepath"
	"regexp"
	"slices"
	"strings"
	"time"

	"github.com/chinmay29hub/failcraft/cli/internal/engine"
)

const (
	runsDir      = "runs"
	idTimeLayout = "20060102T150405Z"
	maxRunBytes  = 1 << 30 // a run file read back is capped at 1 GiB
	maxMetaBytes = 1 << 20 // a meta file is a few hundred bytes; read at most 1 MiB
	maxSuffix    = 100     // ids <id>-2 … <id>-100 for runs saved in the same second
	tmpPrefix    = ".tmp-"
	staleTmp     = time.Hour // a save takes seconds: an older temp directory is what a crash left
)

// idRE is the shape of a run id; it also keeps every id inside the runs directory.
var idRE = regexp.MustCompile(`^([0-9]{8}T[0-9]{6}Z)-([a-z0-9-]{1,40})-([0-9a-f]{16})(?:-([1-9][0-9]{0,2}))?$`)

// Meta is a run's line in `failcraft list`.
type Meta struct {
	ID      string
	Created time.Time
	Design  string
	Checks  map[string]string // check id -> status
}

var (
	now       = time.Now  // tests pin the clock
	writeFile = writeGzip // tests make a write fail
)

// ID is "20061102T150405Z-<design>-<seed>".
func ID(t time.Time, designID, seed string) string {
	return t.UTC().Format(idTimeLayout) + "-" + designID + "-" + seed
}

// Save writes runs/<id>/run.json.gz, ledger.jsonl.gz and <id>.meta.json (mode 0600) and returns the id. The
// files are written in a temp directory that is then renamed, so a run is saved whole or not at all. The meta
// is what List reads, so listing never decompresses a run. When the id is
// taken (same design and seed in the same second) the next free "<id>-2", "<id>-3", … is used.
func Save(home string, rf engine.RunFile, ledger []engine.LedgerEntry, designID string) (string, error) {
	base := ID(now(), designID, rf.Request.Seed)
	if !idRE.MatchString(base) {
		return "", fmt.Errorf("save run: %q is not a valid run id", base)
	}
	b, err := json.Marshal(rf)
	if err != nil {
		return "", err
	}
	var jl bytes.Buffer
	enc := json.NewEncoder(&jl)
	for _, e := range ledger {
		if err := enc.Encode(e); err != nil {
			return "", err
		}
	}
	runs := filepath.Join(home, runsDir)
	if err := os.MkdirAll(runs, 0o700); err != nil {
		return "", err
	}
	if entries, err := os.ReadDir(runs); err == nil {
		sweepStale(runs, entries)
	}
	tmp, err := os.MkdirTemp(runs, tmpPrefix) // mode 0700; not a run id, so List and Open never see it
	if err != nil {
		return "", err
	}
	defer func() { _ = os.RemoveAll(tmp) }() // nothing left there once renamed
	for name, data := range map[string][]byte{"run.json.gz": b, "ledger.jsonl.gz": jl.Bytes()} {
		if err := writeFile(filepath.Join(tmp, name), data); err != nil {
			return "", err
		}
	}
	checks := checksOf(bytes.NewReader(b))
	for n := 1; n <= maxSuffix; n++ {
		id := base
		if n > 1 {
			id = fmt.Sprintf("%s-%d", base, n)
		}
		dir := filepath.Join(runs, id)
		if _, err := os.Lstat(dir); err == nil {
			continue
		} else if !errors.Is(err, fs.ErrNotExist) {
			return "", err
		}
		if err := writeMeta(tmp, metaOf(id, checks)); err != nil { // the id (suffix included) is only known here
			return "", err
		}
		err := os.Rename(tmp, dir)
		if err == nil {
			return id, nil
		}
		if !errors.Is(err, fs.ErrExist) { // lost a race for this id: try the next one
			return "", err
		}
		_ = os.Remove(filepath.Join(tmp, id+".meta.json")) // named for the id we lost
	}
	return "", fmt.Errorf("save run: %s and its %d suffixes are all taken", base, maxSuffix-1)
}

// sweepStale removes the temp directories of saves that crashed (best effort; the real clock, not `now`).
func sweepStale(runs string, entries []fs.DirEntry) {
	for _, e := range entries {
		if !strings.HasPrefix(e.Name(), tmpPrefix) {
			continue
		}
		if fi, err := e.Info(); err == nil && time.Since(fi.ModTime()) > staleTmp {
			_ = os.RemoveAll(filepath.Join(runs, e.Name()))
		}
	}
}

func metaOf(id string, checks map[string]string) Meta {
	m := idRE.FindStringSubmatch(id)
	created, _ := time.Parse(idTimeLayout, m[1]) // the regexp admits only digits; an impossible date leaves zero
	return Meta{ID: id, Created: created, Design: m[2], Checks: checks}
}

// writeMeta replaces dir/<id>.meta.json; the directory is still a private temp one, so a plain write is atomic
// once Save renames it.
func writeMeta(dir string, m Meta) error {
	b, err := json.Marshal(m)
	if err != nil {
		return err
	}
	return os.WriteFile(filepath.Join(dir, m.ID+".meta.json"), b, 0o600) //nolint:gosec // dir is a temp dir, the id is validated
}

func writeGzip(path string, data []byte) error {
	f, err := os.OpenFile(path, os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0o600) //nolint:gosec // dir is built from a validated id
	if err != nil {
		return err
	}
	zw := gzip.NewWriter(f)
	_, err = zw.Write(data)
	if cerr := zw.Close(); err == nil {
		err = cerr
	}
	if cerr := f.Close(); err == nil {
		err = cerr
	}
	return err
}

// List returns the saved runs, newest first, from each run's meta file. A run without a readable meta (saved
// before meta files existed, or a damaged one) is read from its run file; if that fails too it is listed
// without checks.
func List(home string) ([]Meta, error) {
	entries, err := os.ReadDir(filepath.Join(home, runsDir))
	if errors.Is(err, fs.ErrNotExist) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	sweepStale(filepath.Join(home, runsDir), entries)
	var out []Meta
	for _, e := range entries {
		m := idRE.FindStringSubmatch(e.Name())
		if m == nil {
			continue
		}
		meta, ok := readMeta(home, e.Name())
		if !ok {
			meta = metaOf(e.Name(), nil)
			if gz, err := Open(home, e.Name()); err == nil {
				meta.Checks = checkStatuses(gz)
			}
		}
		out = append(out, meta)
	}
	slices.SortFunc(out, func(a, b Meta) int { return strings.Compare(b.ID, a.ID) })
	return out, nil
}

// readMeta reads runs/<id>/<id>.meta.json (os.Root, like Open); ok is false when it is missing, damaged, or
// not this run's.
func readMeta(home, id string) (Meta, bool) {
	root, err := os.OpenRoot(filepath.Join(home, runsDir))
	if err != nil {
		return Meta{}, false
	}
	defer func() { _ = root.Close() }()
	f, err := root.Open(id + "/" + id + ".meta.json")
	if err != nil {
		return Meta{}, false
	}
	defer func() { _ = f.Close() }()
	var m Meta
	if json.NewDecoder(io.LimitReader(f, maxMetaBytes)).Decode(&m) != nil || m.ID != id {
		return Meta{}, false
	}
	return m, true
}

// checkStatuses reads the check statuses out of a gzipped run file.
func checkStatuses(gz []byte) map[string]string {
	zr, err := gzip.NewReader(bytes.NewReader(gz))
	if err != nil {
		return nil
	}
	return checksOf(zr)
}

// checksOf reads the check statuses out of a run file's JSON.
func checksOf(r io.Reader) map[string]string {
	var rf struct {
		Summary struct {
			SimSummary struct {
				Checks []struct{ ID, Status string } `json:"checks"`
			} `json:"sim_summary"`
		} `json:"summary"`
	}
	if json.NewDecoder(io.LimitReader(r, maxRunBytes)).Decode(&rf) != nil { // cap the decompressed size too
		return nil
	}
	out := map[string]string{}
	for _, c := range rf.Summary.SimSummary.Checks {
		out[c.ID] = c.Status
	}
	return out
}

// Open returns the gzipped run file of id. The id must be a valid run id, and the file is read through
// os.Root, so nothing outside the runs directory can be reached, a symlink included.
func Open(home, id string) ([]byte, error) {
	if !idRE.MatchString(id) {
		return nil, fmt.Errorf("invalid run id %q", id)
	}
	root, err := os.OpenRoot(filepath.Join(home, runsDir))
	if err != nil {
		if errors.Is(err, fs.ErrNotExist) {
			return nil, fmt.Errorf("run %s: not found", id)
		}
		return nil, err
	}
	defer func() { _ = root.Close() }()
	f, err := root.Open(id + "/run.json.gz")
	if err != nil {
		if errors.Is(err, fs.ErrNotExist) {
			return nil, fmt.Errorf("run %s: not found", id)
		}
		return nil, err
	}
	defer func() { _ = f.Close() }()
	return io.ReadAll(io.LimitReader(f, maxRunBytes))
}
