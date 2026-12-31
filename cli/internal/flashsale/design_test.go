package flashsale

import (
	"encoding/json"
	"io/fs"
	"os"
	"path/filepath"
	"slices"
	"strconv"
	"strings"
	"testing"
)

func simFS() fs.FS { return os.DirFS("../../../testdata/flashsale") }

func presetRaw(t *testing.T, n int) json.RawMessage {
	t.Helper()
	_, raw, err := ResolveDesign(simFS(), strconv.Itoa(n))
	if err != nil {
		t.Fatal(err)
	}
	return raw
}

// edit decodes a design, lets f change it and encodes it again.
func edit(t *testing.T, raw json.RawMessage, f func(boxes []any, links []any) ([]any, []any)) json.RawMessage {
	t.Helper()
	var m map[string]any
	if err := json.Unmarshal(raw, &m); err != nil {
		t.Fatal(err)
	}
	m["boxes"], m["links"] = f(m["boxes"].([]any), m["links"].([]any))
	out, err := json.Marshal(m)
	if err != nil {
		t.Fatal(err)
	}
	return out
}

func mustDesign(t *testing.T, raw json.RawMessage) Design {
	t.Helper()
	d, err := ParseDesign(raw)
	if err != nil {
		t.Fatal(err)
	}
	return d
}

func TestUnsupportedKindIsSimulationOnly(t *testing.T) {
	raw := edit(t, presetRaw(t, 1), func(b, l []any) ([]any, []any) {
		return append(b, map[string]any{"id": "cache", "kind": "valkey"}), l
	})
	got := mustDesign(t, raw).Unsupported()
	want := []string{"box cache: kind valkey has no real-mode implementation yet (simulation only)"}
	if !slices.Equal(got, want) {
		t.Fatalf("Unsupported() = %q, want %q", got, want)
	}
}

func TestUnsupportedNamesEveryMissingPiece(t *testing.T) {
	for n := 1; n <= 8; n++ {
		if got := mustDesign(t, presetRaw(t, n)).Unsupported(); len(got) != 0 {
			t.Errorf("preset %d: %q", n, got)
		}
	}
	raw := setBox(t, presetRaw(t, 8), "kv", func(b map[string]any) { b["flavor"] = "dragonfly" })
	raw = setBox(t, raw, "orders", func(b map[string]any) { b["broker"] = map[string]any{"kind": "kafka", "consumer": "share"} })
	raw = edit(t, raw, func(b, l []any) ([]any, []any) {
		return append(b, map[string]any{"id": "pg2", "kind": "postgres"}), l
	})
	want := []string{
		"box kv: flavor dragonfly runs for real in P9",
		"box orders: kafka share groups run in simulation only",
		"box pg2: real mode runs at most one postgres box",
	}
	if got := mustDesign(t, raw).Unsupported(); !slices.Equal(got, want) {
		t.Errorf("Unsupported() = %q, want %q", got, want)
	}
}

func TestUnsupportedAsyncBindings(t *testing.T) {
	workerWebhooks := setBox(t, presetRaw(t, 8), "pay", func(b map[string]any) {
		b["webhooks"] = map[string]any{"kind": "on"}
	})
	if got := mustDesign(t, workerWebhooks).Unsupported(); !slices.Equal(got, []string{"box pay: payment webhooks need a checkout payment link"}) {
		t.Errorf("worker-only webhooks support: %q", got)
	}
	sqlOutbox := edit(t, presetRaw(t, 8), func(boxes, links []any) ([]any, []any) {
		for _, item := range links {
			l := item.(map[string]any)
			if l["from"] == "checkout" && l["role"] == storeRole {
				l["to"] = "pg"
			}
		}
		return boxes, links
	})
	if got := mustDesign(t, sqlOutbox).Unsupported(); !slices.Equal(got, []string{"box checkout: outbox checkout requires cache_kv stock"}) {
		t.Errorf("SQL checkout outbox support: %q", got)
	}
}

func TestParseDesignRejectsBadInput(t *testing.T) {
	for _, in := range []string{``, `[]`, `{"boxes":[{"kind":"buyers"}],"links":[]}`, `{"boxes":[{"id":"a"}],"links":[]}`} {
		if _, err := ParseDesign(json.RawMessage(in)); err == nil {
			t.Errorf("ParseDesign(%q) succeeded", in)
		}
	}
}

func TestListPresetsAndIDsOfKind(t *testing.T) {
	ps, err := ListPresets(simFS())
	if err != nil {
		t.Fatal(err)
	}
	// Later plans append presets: pin the P2a four, then require strictly ascending numbers.
	p2a := []string{"01-naive-rmw", "02-select-for-update", "03-optimistic-retry", "04-conditional-update"}
	if len(ps) != 17 {
		t.Fatalf("len(presets) = %d, want 17 (%+v)", len(ps), ps)
	}
	if ps[8].ID != "09-waiting-room" || ps[9].ID != "10-lottery" {
		t.Fatalf("edge presets = %s, %s", ps[8].ID, ps[9].ID)
	}
	for i, id := range p2a {
		if ps[i].ID != id || ps[i].Number != i+1 {
			t.Fatalf("presets[%d] = %+v, want %s", i, ps[i], id)
		}
	}
	for i := 1; i < len(ps); i++ {
		if ps[i].Number <= ps[i-1].Number {
			t.Fatalf("preset numbers must ascend: %+v", ps)
		}
	}
	if got := mustDesign(t, ps[0].Raw).IDsOfKind("checkout"); !slices.Equal(got, []string{"checkout"}) {
		t.Errorf("IDsOfKind = %v", got)
	}
}

func TestResolveDesign(t *testing.T) {
	for _, arg := range []string{"1", "01", "01-naive-rmw", "naive-rmw"} {
		id, raw, err := ResolveDesign(simFS(), arg)
		if err != nil || id != "01-naive-rmw" || !json.Valid(raw) {
			t.Errorf("%q → %q, %v", arg, id, err)
		}
	}
	if id, _, err := ResolveDesign(simFS(), "4"); err != nil || id != "04-conditional-update" {
		t.Errorf("4 → %q, %v", id, err)
	}
	dir := t.TempDir()
	custom := filepath.Join(dir, "mine.json")
	if err := os.WriteFile(custom, presetRaw(t, 2), 0o600); err != nil {
		t.Fatal(err)
	}
	if id, raw, err := ResolveDesign(simFS(), custom); err != nil || id != "custom" || !json.Valid(raw) {
		t.Errorf("path → %q, %v", id, err)
	}
	_, _, err := ResolveDesign(simFS(), "99")
	if err == nil || !strings.Contains(err.Error(), "01-naive-rmw") || !strings.Contains(err.Error(), "04-conditional-update") {
		t.Errorf("99 → %v, want the available ids", err)
	}
	huge := filepath.Join(dir, "huge.json")
	if err := os.WriteFile(huge, []byte(`{"x":"`+strings.Repeat("a", 1<<20)+`"}`), 0o600); err != nil {
		t.Fatal(err)
	}
	if _, _, err := ResolveDesign(simFS(), huge); err == nil || !strings.Contains(err.Error(), "1 MiB") {
		t.Errorf("huge file → %v", err)
	}
	notJSON := filepath.Join(dir, "x.json")
	if err := os.WriteFile(notJSON, []byte("nope"), 0o600); err != nil {
		t.Fatal(err)
	}
	if _, _, err := ResolveDesign(simFS(), notJSON); err == nil {
		t.Error("invalid JSON accepted")
	}
}

func TestResolveScenario(t *testing.T) {
	def, err := ResolveScenario(simFS(), "")
	if err != nil {
		t.Fatal(err)
	}
	var s struct{ Buyers struct{ Count int } }
	if err := json.Unmarshal(def, &s); err != nil || s.Buyers.Count != 2000 {
		t.Errorf("default scenario = %s, %v", def, err)
	}
	if raw, err := ResolveScenario(simFS(), "undersell-demo"); err != nil || !strings.Contains(string(raw), `"stock": 25`) {
		t.Errorf("undersell-demo = %s, %v", raw, err)
	}
	path := filepath.Join(t.TempDir(), "s.json")
	if err := os.WriteFile(path, []byte(`{"a":1}`), 0o600); err != nil {
		t.Fatal(err)
	}
	if raw, err := ResolveScenario(simFS(), path); err != nil || string(raw) != `{"a":1}` {
		t.Errorf("path = %s, %v", raw, err)
	}
	if _, err := ResolveScenario(simFS(), "nope"); err == nil || !strings.Contains(err.Error(), "alibaba-2012-mini") {
		t.Errorf("unknown scenario → %v, want the available names", err)
	}
}

func TestUnsupportedCheckoutSimulationKnobs(t *testing.T) {
	raw := setBox(t, presetRaw(t, 1), "checkout", func(b map[string]any) {
		b["gc_pause"] = map[string]any{"kind": "pauses"}
		b["stock_check"] = "replica"
	})
	design, err := ParseDesign(raw)
	if err != nil {
		t.Fatal(err)
	}
	got := strings.Join(design.Unsupported(), "\n")
	for _, want := range []string{"gc_pause runs in simulation only", "stock_check replica runs in simulation only"} {
		if !strings.Contains(got, want) {
			t.Errorf("Unsupported() = %q, missing %q", got, want)
		}
	}
}

func TestEdgePresetsRunForReal(t *testing.T) {
	for _, n := range []int{9, 10} { // the CDN (Varnish) and the nginx + Envoy limiter now render
		if got := mustDesign(t, presetRaw(t, n)).Unsupported(); len(got) != 0 {
			t.Errorf("preset %d Unsupported() = %v, want none", n, got)
		}
	}
}

func TestUnsupportedModelOnlyStoreVariants(t *testing.T) {
	for box, want := range map[string]string{
		`{"id":"s","kind":"nosql","flavor":{"kind":"aerospike_ap"}}`:                                "nosql tech aerospike_ap has no real-mode implementation",
		`{"id":"s","kind":"cache_kv","flavor":"valkey","replication":{"kind":"sync","replicas":1}}`: "cache_kv replication sync runs in simulation only",
	} {
		d := Design{Boxes: []Box{{ID: "s", Kind: kindOf(t, box), Raw: json.RawMessage(box)}}}
		if got := strings.Join(d.Unsupported(), "; "); !strings.Contains(got, want) {
			t.Errorf("%s: Unsupported() = %q, want %q", box, got, want)
		}
	}
	d := Design{
		Boxes: []Box{{ID: "w", Kind: "worker", Raw: json.RawMessage(`{"id":"w","kind":"worker"}`)}, {ID: "m", Kind: "cache_kv", Raw: json.RawMessage(`{"id":"m","kind":"cache_kv","flavor":"memcached"}`)}},
		Links: []Link{{From: "w", To: "m", Role: "stock_store"}},
	}
	if got := strings.Join(d.Unsupported(), "; "); !strings.Contains(got, "worker on a Memcached stock store runs in simulation only") {
		t.Errorf("Unsupported() = %q", got)
	}
}

// A key-value or NoSQL stock store with no order database cannot run for real: the checkout keeps its orders in
// Postgres. `up` must say so (and the conformance suite skips it) instead of failing while it renders.
func TestUnsupportedNoSQLStockWithoutOrderStore(t *testing.T) {
	d := mustDesign(t, edit(t, presetRaw(t, 4), func(b, l []any) ([]any, []any) {
		b[3] = map[string]any{"id": "pg", "kind": "nosql", "flavor": map[string]any{"kind": "dynamodb", "item_wcu": 1000},
			"op_time": map[string]any{"kind": "exponential", "mean_ns": 3000000}, "strategy": map[string]any{"kind": "conditional_update"}}
		return b, l
	}))
	got := strings.Join(d.Unsupported(), "\n")
	if !strings.Contains(got, "box checkout: a nosql stock store needs an order store") {
		t.Fatalf("Unsupported() = %q", got)
	}
}

func TestKubeSimulationOnlyFlagsScheduledRollingUpdates(t *testing.T) {
	for preset, want := range map[string]bool{"11": false, "12": true, "15": true} {
		_, raw, err := ResolveDesign(os.DirFS("../../../testdata/flashsale"), preset)
		if err != nil {
			t.Fatal(err)
		}
		d, err := ParseDesign(raw)
		if err != nil {
			t.Fatal(err)
		}
		if got := len(d.KubeSimulationOnly()) > 0; got != want {
			t.Errorf("preset %s: simulation only = %v, want %v", preset, got, want)
		}
	}
}
