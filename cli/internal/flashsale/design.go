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
)

const SimID = "flashsale"

const (
	maxFileBytes    = 1 << 20 // a design or scenario file passed by path
	defaultScenario = "alibaba-2012-mini"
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

var legacyRealKinds = []string{"buyers", "load_balancer", "checkout", "postgres", "payment"}
var asyncRealKinds = []string{"connection_pooler", "cache_kv", "nosql", "queue_stream", "worker", "outbox_relay", "reservation_expiry", "reconciler"}

// IsAdmissionKind reports whether a box hosts an in-path admission service.
func IsAdmissionKind(kind string) bool {
	switch kind {
	case "waiting_room", "lottery", "bot_filter":
		return true
	default:
		return false
	}
}

// Unsupported lists real-mode limits on the default Docker target.
func (d Design) Unsupported() []string {
	return d.UnsupportedFor("docker")
}

// UnsupportedFor lists target-specific limits in design order. The engine validates the graph.
func (d Design) UnsupportedFor(target string) []string {
	var out []string
	seen := map[string]bool{}
	byID := make(map[string]Box, len(d.Boxes))
	for _, b := range d.Boxes {
		byID[b.ID] = b
	}
	for _, b := range d.Boxes {
		kube := isKubeKind(b.Kind)
		if kube && target != "k8s" {
			out = append(out, fmt.Sprintf("box %s: kind %s runs only on the Kubernetes target (--target k8s)", b.ID, b.Kind))
			continue
		}
		_, registered := renderers[KindTech{b.Kind, techOf(b)}]
		if !kube && !registered && !hasRenderer(b.Kind) && !slices.Contains(legacyRealKinds, b.Kind) && !slices.Contains(asyncRealKinds, b.Kind) && !IsAdmissionKind(b.Kind) && b.Kind != "bots" {
			out = append(out, fmt.Sprintf("box %s: kind %s has no real-mode implementation yet (simulation only)", b.ID, b.Kind))
			continue
		}
		if !kube && techMissing(b) {
			out = append(out, fmt.Sprintf("box %s: %s tech %s has no real-mode implementation yet (simulation only)", b.ID, b.Kind, techOf(b)))
			continue
		}
		if target == "k8s" && kubeDockerOnly(b) {
			out = append(out, errDockerOnly(b).Error())
			continue
		}
		multiple := b.Kind == "deployment" || b.Kind == "autoscaler" || b.Kind == "health_probes" || b.Kind == "chaos"
		if seen[b.Kind] && !multiple {
			out = append(out, fmt.Sprintf("box %s: real mode runs at most one %s box", b.ID, b.Kind))
		}
		seen[b.Kind] = true
		out = append(out, b.unsupportedFields(target)...)
		out = append(out, d.unsupportedBindings(b, byID)...)
	}
	if target == "k8s" {
		if err := kubeFront(d); err != nil {
			out = append(out, err.Error())
		}
	}
	return out
}

// KubeSimulationOnly lists what keeps a design from a real run on --target k8s although it renders:
// a scheduled rolling update (up refuses it when it plans the workloads).
func (d Design) KubeSimulationOnly() []string {
	var out []string
	for _, b := range d.Boxes {
		var w struct {
			Rollout struct{ Kind string } `json:"rollout"`
		}
		if b.Kind == "deployment" && json.Unmarshal(b.Raw, &w) == nil && w.Rollout.Kind == "rolling_update" {
			out = append(out, fmt.Sprintf("box %s: scheduled rolling updates run in simulation only", b.ID))
		}
	}
	return out
}

func (d Design) linkTarget(from, role string) string {
	for _, l := range d.Links {
		if l.From == from && l.Role == role {
			return l.To
		}
	}
	return ""
}

// HTTPNext is the box receiving requests from the caller on its HTTP link.
func (d Design) HTTPNext(from string) string { return d.linkTarget(from, "http") }

// hasOrderStore reports whether the checkout's orders have a database: an order link on the checkout, or on the
// worker that consumes the queue it publishes to.
func (d Design) hasOrderStore(checkout Box) bool {
	if d.linkTarget(checkout.ID, orderRole) != "" {
		return true
	}
	queue := d.linkTarget(checkout.ID, producerRole)
	for _, l := range d.Links {
		if queue != "" && l.Role == consumerRole && l.To == queue && d.linkTarget(l.From, orderRole) != "" {
			return true
		}
	}
	return false
}

// unsupportedBindings checks combinations whose services cannot run the requested protocol.
func (d Design) unsupportedBindings(b Box, byID map[string]Box) []string {
	switch b.Kind {
	case "checkout":
		postgres := func(target string) string {
			if byID[target].Kind == "connection_pooler" {
				target = d.linkTarget(target, upstreamRole)
			}
			if byID[target].Kind == "postgres" {
				return target
			}
			return ""
		}
		if s := byID[d.linkTarget(b.ID, storeRole)]; (s.Kind == "cache_kv" || s.Kind == "nosql") && !d.hasOrderStore(b) {
			return []string{fmt.Sprintf("box %s: a %s stock store needs an order store (a postgres on an order link of the checkout or of its queue worker); without one the design runs in simulation only", b.ID, s.Kind)}
		}
		if pg := postgres(d.linkTarget(b.ID, storeRole)); pg != "" {
			if d.linkTarget(b.ID, producerRole) != "" {
				return []string{fmt.Sprintf("box %s: direct queue checkout requires cache_kv stock", b.ID)}
			}
			for _, l := range d.Links {
				if l.Role == outboxRole && postgres(l.To) == pg {
					return []string{fmt.Sprintf("box %s: outbox checkout requires cache_kv stock", b.ID)}
				}
			}
		}
	case "worker", "reconciler", "reservation_expiry":
		if kv := byID[d.linkTarget(b.ID, storeRole)]; kv.Kind == "cache_kv" && techOf(kv) == "memcached" {
			return []string{fmt.Sprintf("box %s: %s on a Memcached stock store runs in simulation only (only checkout speaks Memcached)", b.ID, b.Kind)}
		}
	case "payment":
		var fields struct{ Webhooks designKind }
		_ = json.Unmarshal(b.Raw, &fields)
		if fields.Webhooks.Kind == "on" {
			var checkout, worker bool
			for _, l := range d.Links {
				if l.To == b.ID && l.Role == paymentRole {
					checkout = checkout || byID[l.From].Kind == "checkout" || byID[l.From].Kind == "order_saga" // a saga's checkout holds the link too
					worker = worker || byID[l.From].Kind == "worker"
				}
			}
			if worker && !checkout {
				return []string{fmt.Sprintf("box %s: payment webhooks need a checkout payment link", b.ID)}
			}
		}
	}
	return nil
}

type designKind struct {
	Kind string `json:"kind"`
}

func (b Box) unsupportedFields(target string) []string {
	var fields struct {
		GCPause           designKind `json:"gc_pause"`
		StockCheck        string     `json:"stock_check"`
		PerUserLimit      string     `json:"per_user_limit_check"`
		RejectBeforeStart bool       `json:"reject_before_start"`
		Strategy          designKind `json:"strategy"`
		Replication       designKind `json:"replication"`
		Flavor            string     `json:"flavor"`
		PinProb           float64    `json:"pin_prob"`
		Broker            struct {
			Kind     string `json:"kind"`
			Consumer string `json:"consumer"`
		} `json:"broker"`
		Mode        json.RawMessage `json:"mode"`
		Replicas    uint32          `json:"replicas"`
		Datacenters uint32          `json:"datacenters"`
	}
	// The engine validates field types. This check only reports unsupported behavior.
	_ = json.Unmarshal(b.Raw, &fields)
	var out []string
	report := func(format string, args ...any) {
		out = append(out, fmt.Sprintf("box %s: ", b.ID)+fmt.Sprintf(format, args...))
	}
	switch b.Kind {
	case "load_balancer":
		if _, err := lbCheck(b); err != nil {
			out = append(out, err.Error())
		}
	case "rate_limiter":
		if _, err := limiterCheck(b); err != nil {
			out = append(out, err.Error())
		}
	}
	switch b.Kind {
	case "waiting_room", "lottery", "bot_filter":
		if fields.Replicas > 1 {
			report("replicas > 1 needs shared admission state (simulation only)")
		}
		if fields.Datacenters > 1 {
			report("datacenters > 1 needs shared admission state (simulation only)")
		}
	case "checkout":
		if fields.GCPause.Kind != "" && fields.GCPause.Kind != "none" {
			report("gc_pause runs in simulation only")
		}
		if fields.StockCheck != "" && fields.StockCheck != "none" {
			report("stock_check %s runs in simulation only", fields.StockCheck)
		}
		if fields.PerUserLimit == "locking_read" {
			report("per_user_limit_check locking_read runs in simulation only")
		}
		if fields.RejectBeforeStart {
			report("reject_before_start runs in simulation only")
		}
	case "mysql":
		if !slices.Contains([]string{"naive_rmw", "select_for_update", "conditional_update", "optimistic"}, fields.Strategy.Kind) {
			report("strategy %s runs on MySQL in simulation only", fields.Strategy.Kind)
		}
		if fields.Replication.Kind != "" && fields.Replication.Kind != "none" {
			report("mysql replication runs in simulation only")
		}
	case "cache_kv":
		if !slices.Contains([]string{"valkey", "redis", "memcached"}, fields.Flavor) {
			report("flavor %s runs for real in P9", fields.Flavor)
		}
		if k := fields.Replication.Kind; k != "" && k != "none" && k != "async" {
			report("cache_kv replication %s runs in simulation only (real replicas are asynchronous)", k)
		}
	case "distributed_sql":
		if !slices.Contains([]string{"naive_rmw", "select_for_update", "conditional_update", "optimistic"}, fields.Strategy.Kind) {
			report("strategy %s runs on %s in simulation only", fields.Strategy.Kind, techOf(b))
		}
	case "connection_pooler":
		if fields.Flavor != "pgbouncer" && fields.Flavor != "proxysql" {
			report("flavor %s runs for real in P9", fields.Flavor)
		}
		if fields.PinProb != 0 && fields.Flavor != "proxysql" { // ProxySQL pins through SET @var; PgBouncer has no equivalent here
			report("pin_prob runs in simulation only")
		}
	case "queue_stream":
		if !slices.Contains([]string{"rabbitmq", "kafka", "nats", "redis_streams", "sqs"}, fields.Broker.Kind) {
			report("broker %s runs in simulation only", fields.Broker.Kind)
		}
		if fields.Broker.Kind == "kafka" && fields.Broker.Consumer == "share" {
			report("kafka share groups run in simulation only")
		}
	}
	switch k := fields.Strategy.Kind; {
	case k == "redis_lock" || k == "advisory_lock" || (k == "kv_decr" && fields.Flavor != "memcached"):
		report("strategy %s runs for real in a later phase", k)
	case b.Kind == "nosql" && k != "conditional_update" && k != "bucketed":
		report("strategy %s runs on DynamoDB in simulation only", k)
	}
	return out
}

func (d Design) requiresManagedCompose() bool {
	for _, b := range d.Boxes {
		if slices.Contains(asyncRealKinds, b.Kind) {
			return true
		}
		if b.Kind == "postgres" {
			var fields struct {
				Strategy designKind `json:"strategy"`
			}
			_ = json.Unmarshal(b.Raw, &fields)
			switch fields.Strategy.Kind {
			case "group_commit", "bucketed", "row_per_unit":
				return true
			}
		}
	}
	return false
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
	if errors.Is(err, fs.ErrNotExist) && looksLikePath(arg) {
		return "", nil, fmt.Errorf("design file %q does not exist", arg)
	}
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
	if errors.Is(err, fs.ErrNotExist) && looksLikePath(arg) {
		return nil, fmt.Errorf("scenario file %q does not exist", arg)
	}
	if errors.Is(err, fs.ErrNotExist) {
		files, _ := fs.Glob(sim, "scenarios/*.json")
		for i, f := range files {
			files[i] = strings.TrimSuffix(path.Base(f), ".json")
		}
		return nil, fmt.Errorf("unknown scenario %q: use a name from [%s], or the path of a scenario file", arg, strings.Join(files, ", "))
	}
	return raw, err
}

func looksLikePath(arg string) bool {
	return strings.ContainsAny(arg, `/\`) || strings.HasSuffix(arg, ".json")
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
