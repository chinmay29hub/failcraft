// Package flashsale maps a FlashSale design (the P2a design JSON) onto real containers.
package flashsale

import (
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"os"
	"path"
	"regexp"
	"slices"
	"strconv"
	"strings"

	"github.com/chinmay29hub/failcraft/cli/internal/addons"
)

const SimID = "flashsale"

const (
	maxFileBytes    = 1 << 20 // a design or scenario file passed by path
	defaultScenario = "alibaba-2012-mini"
	topologyMsg     = "design: real mode runs buyers → one load_balancer → one checkout → one postgres, with at most one payment box (simulation only)"
)

// Box keeps the raw JSON of a box so each renderer reads only the fields it needs.
type Box struct {
	ID, Kind string
	Raw      json.RawMessage
}

type Link struct{ From, To, Role string }

type Design struct {
	Boxes []Box
	Links []Link
}

// ParseDesign reads the design JSON. Field-level validation is the engine's job (P2a rules).
func ParseDesign(raw json.RawMessage) (Design, error) {
	var w struct {
		Boxes []json.RawMessage `json:"boxes"`
		Links []Link            `json:"links"`
	}
	if err := json.Unmarshal(raw, &w); err != nil {
		return Design{}, fmt.Errorf("design: %w", err)
	}
	var d Design
	for i, r := range w.Boxes {
		var h struct{ ID, Kind string }
		if err := json.Unmarshal(r, &h); err != nil {
			return Design{}, fmt.Errorf("design: box %d: %w", i, err)
		}
		if h.ID == "" || h.Kind == "" {
			return Design{}, fmt.Errorf("design: box %d needs an id and a kind", i)
		}
		d.Boxes = append(d.Boxes, Box{ID: h.ID, Kind: h.Kind, Raw: r})
	}
	d.Links = w.Links
	return d, nil
}

// IDsOfKind lists the ids of the boxes of one kind, in design order.
func (d Design) IDsOfKind(kind string) []string {
	var ids []string
	for _, b := range d.Boxes {
		if b.Kind == kind {
			ids = append(ids, b.ID)
		}
	}
	return ids
}

var realKinds = []string{"buyers", "load_balancer", "checkout", "postgres", "payment"}

// Unsupported lists, one line per problem, why this design cannot run for real. Empty means it runs.
func (d Design) Unsupported() []string {
	var out []string
	kind := map[string]string{} // id → kind, supported boxes only
	for _, b := range d.Boxes {
		if b.Kind == "checkout" {
			var fields struct {
				GCPause struct {
					Kind string `json:"kind"`
				} `json:"gc_pause"`
				StockCheck string `json:"stock_check"`
			}
			// The engine validates field types; this check only reports supported behaviour.
			_ = json.Unmarshal(b.Raw, &fields)
			if fields.GCPause.Kind != "" && fields.GCPause.Kind != "none" {
				out = append(out, fmt.Sprintf("box %s: gc_pause runs in simulation only", b.ID))
			}
			if fields.StockCheck != "" && fields.StockCheck != "none" {
				out = append(out, fmt.Sprintf("box %s: stock_check %s runs in simulation only", b.ID, fields.StockCheck))
			}
		}
		if slices.Contains(realKinds, b.Kind) {
			kind[b.ID] = b.Kind
		} else {
			out = append(out, fmt.Sprintf("box %s: kind %s has no real-mode implementation yet (simulation only)", b.ID, b.Kind))
		}
	}
	if !d.topologyOK(kind) {
		out = append(out, topologyMsg)
	}
	return out
}

// AddonsFor lists the cluster add-ons a design needs on the Kubernetes target: the defaults for now.
func AddonsFor(_ Design) []string { return slices.Clone(addons.DefaultAddons) }

// topologyOK: one buyers, one load_balancer, one checkout, one postgres, at most one payment, and exactly
// the links buyers→lb, lb→checkout, checkout→postgres and (with a payment box) checkout→payment.
// Links to boxes of other kinds are reported by their own line and ignored here.
func (d Design) topologyOK(kind map[string]string) bool {
	one := map[string]string{} // kind → the id, when there is exactly one
	count := map[string]int{}
	for id, k := range kind {
		count[k]++
		one[k] = id
	}
	for _, k := range []string{"buyers", "load_balancer", "checkout", "postgres"} {
		if count[k] != 1 {
			return false
		}
	}
	if count["payment"] > 1 {
		return false
	}
	want := []Link{
		{one["buyers"], one["load_balancer"], "http"},
		{one["load_balancer"], one["checkout"], "http"},
		{one["checkout"], one["postgres"], "stock_store"},
	}
	if p, ok := one["payment"]; ok {
		want = append(want, Link{one["checkout"], p, "payment_provider"})
	}
	var have []Link
	for _, l := range d.Links {
		if kind[l.From] != "" && kind[l.To] != "" {
			have = append(have, l)
		}
	}
	less := func(a, b Link) int {
		return strings.Compare(a.From+"\x00"+a.To+"\x00"+a.Role, b.From+"\x00"+b.To+"\x00"+b.Role)
	}
	slices.SortFunc(want, less)
	slices.SortFunc(have, less)
	return slices.Equal(want, have)
}

// Preset is one shipped design. ID is the file stem, e.g. "01-naive-rmw".
type Preset struct {
	Number int
	ID     string
	Raw    json.RawMessage
}

var presetRE = regexp.MustCompile(`^(\d{2})-([a-z0-9-]+)$`)

// ListPresets reads sim's presets/*.json, ordered by number.
func ListPresets(sim fs.FS) ([]Preset, error) {
	files, err := fs.Glob(sim, "presets/*.json")
	if err != nil {
		return nil, err
	}
	var out []Preset
	for _, f := range files {
		id := strings.TrimSuffix(path.Base(f), ".json")
		m := presetRE.FindStringSubmatch(id)
		if m == nil {
			return nil, fmt.Errorf("preset file %s: name must look like 01-some-slug.json", f)
		}
		raw, err := fs.ReadFile(sim, f)
		if err != nil {
			return nil, err
		}
		n, _ := strconv.Atoi(m[1])
		out = append(out, Preset{Number: n, ID: id, Raw: raw})
	}
	slices.SortFunc(out, func(a, b Preset) int { return a.Number - b.Number })
	if len(out) == 0 {
		return nil, errors.New("no presets found")
	}
	return out, nil
}

// ResolveDesign finds a design: "1".."N" or "01".., the id, the slug after "NN-", or a file path (id "custom").
func ResolveDesign(sim fs.FS, arg string) (id string, raw json.RawMessage, err error) {
	ps, err := ListPresets(sim)
	if err != nil {
		return "", nil, err
	}
	n, numErr := strconv.Atoi(arg)
	for _, p := range ps {
		if p.ID == arg || strings.TrimPrefix(p.ID, fmt.Sprintf("%02d-", p.Number)) == arg || (numErr == nil && p.Number == n) {
			return p.ID, p.Raw, nil
		}
	}
	raw, err = readJSONFile(arg)
	if errors.Is(err, fs.ErrNotExist) {
		ids := make([]string, len(ps))
		for i, p := range ps {
			ids[i] = p.ID
		}
		return "", nil, fmt.Errorf("unknown design %q: use a number or id from [%s], or the path of a design file", arg, strings.Join(ids, ", "))
	}
	if err != nil {
		return "", nil, err
	}
	return "custom", raw, nil
}

// ResolveScenario finds a scenario: "" is alibaba-2012-mini, otherwise a file stem or a file path.
func ResolveScenario(sim fs.FS, arg string) (json.RawMessage, error) {
	if arg == "" {
		arg = defaultScenario
	}
	if !strings.ContainsAny(arg, `/\`) && !strings.HasSuffix(arg, ".json") {
		if raw, err := fs.ReadFile(sim, "scenarios/"+arg+".json"); err == nil {
			return raw, nil
		}
	}
	raw, err := readJSONFile(arg)
	if errors.Is(err, fs.ErrNotExist) {
		files, _ := fs.Glob(sim, "scenarios/*.json")
		for i, f := range files {
			files[i] = strings.TrimSuffix(path.Base(f), ".json")
		}
		return nil, fmt.Errorf("unknown scenario %q: use a name from [%s], or the path of a scenario file", arg, strings.Join(files, ", "))
	}
	return raw, err
}

// readJSONFile reads a regular file of at most 1 MiB that holds valid JSON.
func readJSONFile(p string) (json.RawMessage, error) {
	f, err := os.Open(p) //nolint:gosec // the path is the user's own argument
	if err != nil {
		return nil, err
	}
	defer func() { _ = f.Close() }()
	fi, err := f.Stat()
	if err != nil {
		return nil, err
	}
	if !fi.Mode().IsRegular() {
		return nil, fmt.Errorf("%s is not a regular file", p)
	}
	b, err := io.ReadAll(io.LimitReader(f, maxFileBytes+1))
	if err != nil {
		return nil, err
	}
	if len(b) > maxFileBytes {
		return nil, fmt.Errorf("%s is larger than 1 MiB", p)
	}
	if !json.Valid(b) {
		return nil, fmt.Errorf("%s is not valid JSON", p)
	}
	return b, nil
}
