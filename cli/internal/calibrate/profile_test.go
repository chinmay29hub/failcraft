package calibrate

import (
	"bytes"
	"encoding/json"
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"testing"

	"github.com/chinmay29hub/failcraft/cli/internal/engine"
)

const publishedFixture = "flashsale/profiles/published.json"

func calibratedProfile(id, created string) engine.Profile {
	return engine.Profile{
		SchemaVersion: 1, Sim: "flashsale", Source: "calibrated", ID: id, Name: "Local profile", Created: created,
		Components: []engine.ComponentProfile{{Kind: "postgres", Method: "Local test data"}},
	}
}

func TestInvalidProfileVectors(t *testing.T) {
	var vectors struct {
		Base  string
		Cases []struct {
			Name, Error string
			Set         map[string]json.RawMessage
		}
	}
	if err := json.Unmarshal(readFixture(t, "calibration/invalid-profiles.json"), &vectors); err != nil {
		t.Fatal(err)
	}
	base := readFixture(t, vectors.Base)
	for _, tt := range vectors.Cases {
		t.Run(tt.Name, func(t *testing.T) {
			doc := fixtureJSON(t, base)
			for pointer, value := range tt.Set {
				doc = setFixtureValue(t, doc, pointer, fixtureJSON(t, value))
			}
			data, err := json.Marshal(doc)
			if err != nil {
				t.Fatal(err)
			}
			if _, err := Parse(data); err == nil || !strings.Contains(err.Error(), tt.Error) {
				t.Fatalf("Parse error = %v, want %q", err, tt.Error)
			}
		})
	}
}

func TestResolve(t *testing.T) {
	home := t.TempDir()
	published := readFixture(t, publishedFixture)
	want := func(arg, id string) {
		t.Helper()
		p, err := Resolve(home, arg, published)
		if err != nil || p.ID != id {
			t.Fatalf("Resolve %q = %q, %v, want %q", arg, p.ID, err, id)
		}
	}
	want("", "published")
	want("auto", "published")
	older, err := Save(home, calibratedProfile("older", "2026-01-02T01:00:00+04:00"))
	if err != nil {
		t.Fatal(err)
	}
	if _, err := Save(home, calibratedProfile("newest", "2026-01-01T23:00:00Z")); err != nil {
		t.Fatal(err)
	}
	want("auto", "newest")
	want("published", "published")
	want("older", "older")
	want(older, "older")
}

func TestResolveAutoSkipsBadFiles(t *testing.T) {
	home := t.TempDir()
	valid := calibratedProfile("valid", "2026-01-01T01:00:00Z")
	if _, err := Save(home, valid); err != nil {
		t.Fatal(err)
	}
	bad := filepath.Join(home, "profiles", "bad.json")
	if err := os.WriteFile(bad, []byte(`{"schema_version":99}`), 0o600); err != nil {
		t.Fatal(err)
	}
	published := readFixture(t, publishedFixture)
	p, err := Resolve(home, "auto", published)
	if err != nil || p.ID != valid.ID {
		t.Fatalf("auto with bad profile = %q, %v", p.ID, err)
	}
	if _, err := Resolve(home, "bad", published); err == nil || !strings.Contains(err.Error(), "schema_version 99") {
		t.Fatalf("explicit bad profile error = %v", err)
	}
}

func TestResolveRejectsUnknownNames(t *testing.T) {
	home := t.TempDir()
	published := readFixture(t, publishedFixture)
	for _, arg := range []string{"nope", "../x"} {
		if _, err := Resolve(home, arg, published); err == nil || !strings.Contains(err.Error(), "no profile \""+arg+"\": use auto, published") {
			t.Fatalf("Resolve %q error = %v", arg, err)
		}
	}
	if _, err := Save(home, calibratedProfile("local", "2026-01-01T00:00:00Z")); err != nil {
		t.Fatal(err)
	}
	outside := filepath.Join(t.TempDir(), "external.json")
	if err := os.WriteFile(outside, published, 0o600); err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink(outside, filepath.Join(home, "profiles", "outside.json")); err != nil {
		t.Fatal(err)
	}
	if _, err := Resolve(home, "outside", published); err == nil {
		t.Fatal("resolved a profile ID through a symlink outside profiles")
	}
}

func TestSaveUsesPrivateModes(t *testing.T) {
	home := t.TempDir()
	want := calibratedProfile("private", "2026-01-01T01:00:00Z")
	path, err := Save(home, want)
	if err != nil {
		t.Fatal(err)
	}
	for name, mode := range map[string]os.FileMode{path: 0o600, filepath.Dir(path): 0o700} {
		fi, err := os.Stat(name)
		if err != nil {
			t.Fatal(err)
		}
		if fi.Mode().Perm() != mode {
			t.Fatalf("%s mode = %o, want %o", name, fi.Mode().Perm(), mode)
		}
	}
	profiles, err := List(home)
	if err != nil || !reflect.DeepEqual(profiles, []engine.Profile{want}) {
		t.Fatalf("List = %+v, %v, want %+v", profiles, err, want)
	}
}

func TestSaveRejectsSymlinkedProfilesDirectory(t *testing.T) {
	home, outside := t.TempDir(), t.TempDir()
	if err := os.Symlink(outside, filepath.Join(home, "profiles")); err != nil {
		t.Fatal(err)
	}
	p := calibratedProfile("private", "2026-01-01T01:00:00Z")
	if _, err := Save(home, p); err == nil {
		t.Fatal("saved through a symlink outside the profiles directory")
	}
	if entries, err := os.ReadDir(outside); err != nil || len(entries) != 0 {
		t.Fatalf("outside directory = %v, %v, want empty", entries, err)
	}
}

func TestProfileFileTooLarge(t *testing.T) {
	path := filepath.Join(t.TempDir(), "large.json")
	if err := os.WriteFile(path, bytes.Repeat([]byte(" "), MaxProfileBytes+1), 0o600); err != nil {
		t.Fatal(err)
	}
	if _, err := Resolve(t.TempDir(), path, nil); err == nil || !strings.Contains(err.Error(), "profile file is larger than 1 MiB") {
		t.Fatalf("large profile error = %v", err)
	}
}

func TestProfileRejectsTrailingJSON(t *testing.T) {
	data := append(readFixture(t, publishedFixture), []byte(`{}`)...)
	if _, err := Parse(data); err == nil {
		t.Fatal("accepted a second JSON value")
	}
}

func TestResolveByNameTakesTheNewestCalibratedProfile(t *testing.T) {
	home := t.TempDir()
	published := readFixture(t, publishedFixture)
	old := calibratedProfile("cal-a", "2026-01-01T00:00:00Z") // sorts first by id, so only the date can pick cal-z
	old.Name = "laptop"
	newer := calibratedProfile("cal-z", "2026-02-01T00:00:00Z")
	newer.Name = "laptop"
	clash := calibratedProfile("cal-m", "2026-03-01T00:00:00Z") // its name is another profile's id
	clash.Name = "cal-a"
	for _, p := range []engine.Profile{old, newer, clash} {
		if _, err := Save(home, p); err != nil {
			t.Fatal(err)
		}
	}
	if p, err := Resolve(home, "laptop", published); err != nil || p.ID != "cal-z" {
		t.Fatalf("Resolve by name = %q, %v, want cal-z", p.ID, err)
	}
	if p, err := Resolve(home, "cal-a", published); err != nil || p.ID != "cal-a" {
		t.Fatalf("an id must win over a name: %q, %v", p.ID, err)
	}
	if _, err := Resolve(home, "desktop", published); err == nil || !strings.Contains(err.Error(), "profile name or id") {
		t.Fatalf("unknown name error = %v", err)
	}
}
