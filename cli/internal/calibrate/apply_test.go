package calibrate

import (
	"bytes"
	"encoding/json"
	"os"
	"reflect"
	"strconv"
	"strings"
	"testing"
)

const testdata = "../../../testdata"

func readFixture(t *testing.T, path string) []byte {
	t.Helper()
	root, err := os.OpenRoot(testdata)
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = root.Close() }()
	data, err := root.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	return data
}

func fixtureJSON(t *testing.T, raw []byte) any {
	t.Helper()
	dec := json.NewDecoder(bytes.NewReader(raw))
	dec.UseNumber()
	var v any
	if err := dec.Decode(&v); err != nil {
		t.Fatal(err)
	}
	return v
}

func setFixtureValue(t *testing.T, doc any, pointer string, value any) any {
	t.Helper()
	if pointer == "" {
		return value
	}
	part, rest, hasRest := strings.Cut(strings.TrimPrefix(pointer, "/"), "/")
	if hasRest {
		rest = "/" + rest
	}
	part = strings.NewReplacer("~1", "/", "~0", "~").Replace(part)
	switch node := doc.(type) {
	case map[string]any:
		node[part] = setFixtureValue(t, node[part], rest, value)
	case []any:
		i, err := strconv.Atoi(part)
		if err != nil || i < 0 || i > len(node) {
			t.Fatalf("invalid fixture index %q", part)
		}
		if i == len(node) {
			return append(node, setFixtureValue(t, nil, rest, value))
		}
		node[i] = setFixtureValue(t, node[i], rest, value)
	default:
		t.Fatalf("cannot apply fixture pointer %q to %T", pointer, doc)
	}
	return doc
}

func TestApplyProfileVectors(t *testing.T) {
	var vectors struct {
		Version int
		Cases   []struct {
			Name, Design string
			Profile      json.RawMessage
			Changed      int
			Expect       map[string]json.RawMessage
		}
	}
	if err := json.Unmarshal(readFixture(t, "calibration/apply-profile.json"), &vectors); err != nil {
		t.Fatal(err)
	}
	for _, tt := range vectors.Cases {
		t.Run(tt.Name, func(t *testing.T) {
			raw := tt.Profile
			var path string
			if json.Unmarshal(raw, &path) == nil {
				raw = readFixture(t, path)
			}
			p, err := Parse(raw)
			if err != nil {
				t.Fatal(err)
			}
			design := readFixture(t, tt.Design)
			out, changed, err := Apply(design, p)
			if err != nil || changed != tt.Changed {
				t.Fatalf("Apply changed %d, err %v, want %d", changed, err, tt.Changed)
			}
			want := fixtureJSON(t, design)
			for pointer, v := range tt.Expect {
				want = setFixtureValue(t, want, pointer, fixtureJSON(t, v))
			}
			if got := fixtureJSON(t, out); !reflect.DeepEqual(got, want) {
				t.Errorf("Apply output disagrees with vector expectation")
			}
			if changed == 0 && !bytes.Equal(out, design) {
				t.Error("unchanged design bytes changed")
			}
		})
	}
}

func TestApplyPreservesLargeIntegers(t *testing.T) {
	p := calibratedProfile("local", "2026-11-29T00:00:00Z")
	p.Components[0].StmtTime = json.RawMessage(`{"kind":"constant","ns":7}`)
	design := json.RawMessage(`{"seed":18446744073709551615,"boxes":[{"kind":"postgres","stmt_time":{"kind":"constant","ns":1}},{"kind":"postgres","stmt_time":{"kind":"constant","ns":2}}]}`)
	out, changed, err := Apply(design, p)
	if err != nil || changed != 2 || !bytes.Contains(out, []byte("18446744073709551615")) {
		t.Fatalf("Apply = %s, changed %d, err %v", out, changed, err)
	}
}
