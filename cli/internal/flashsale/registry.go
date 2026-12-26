package flashsale

import (
	"cmp"
	"encoding/json"
	"fmt"
	"slices"

	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

// KindTech names one real-mode implementation: a box kind and the technology behind it.
type KindTech struct{ Kind, Tech string }

type renderFn func(r *renderer, b Box) ([]stack.Service, error)

var renderers = map[KindTech]renderFn{}

// register adds the renderer of one (kind, tech). It runs from init(), so a duplicate is a programming error.
func register(k KindTech, fn renderFn) {
	if _, dup := renderers[k]; dup {
		panic(fmt.Sprintf("flashsale: renderer for %s/%s registered twice", k.Kind, k.Tech))
	}
	renderers[k] = fn
}

// defaultTech is the technology a box runs when its design names none. Kinds absent here have no default
// (bot_filter and cdn keep "" in the catalogue manifest; queue_stream takes its broker).
var defaultTech = map[string]string{
	"load_balancer": "nginx", "cache_kv": "valkey", "connection_pooler": "pgbouncer", "distributed_sql": "yugabyte",
	"nosql": "dynamodb", "cdn": "varnish", "bot_filter": "crowdsec", "rate_limiter": "nginx_envoy", "gateway": "envoy_gateway",
}

// builtinReal is what the switch in Services runs without a registry entry, keyed as the catalogue manifest is.
var builtinReal = []KindTech{
	{"buyers", ""}, {"bots", ""}, {"checkout", ""}, {"chaos", ""}, {"deployment", ""}, {"payment", ""}, {"postgres", ""},
	{"lottery", ""}, {"waiting_room", ""}, {"bot_filter", ""}, {"worker", ""}, {"outbox_relay", ""}, {"reconciler", ""},
	{"reservation_expiry", ""}, {"load_balancer", "nginx"}, {"cache_kv", "valkey"}, {"connection_pooler", "pgbouncer"},
	{"queue_stream", "rabbitmq"}, {"postgres", "patroni"}, {"outbox_relay", "debezium"},
}

// techOf is the box's technology: its `tech`, else its `flavor` (a name, or an object with a kind), else the
// broker kind of a queue, else the kind's default, else "".
func techOf(b Box) string {
	var f struct {
		Tech   string          `json:"tech"`
		Flavor json.RawMessage `json:"flavor"`
		Broker designKind      `json:"broker"`
	}
	_ = json.Unmarshal(b.Raw, &f) // the engine validates field types
	t := f.Tech
	if t == "" || t == "default" {
		var name string
		var obj designKind
		if json.Unmarshal(f.Flavor, &name) == nil {
			t = name
		} else if json.Unmarshal(f.Flavor, &obj) == nil {
			t = obj.Kind
		}
	}
	if (t == "" || t == "default") && b.Kind == "queue_stream" {
		t = f.Broker.Kind
	}
	if t == "" || t == "default" {
		t = defaultTech[b.Kind]
	}
	return t
}

// RealSupport lists every (kind, tech) that runs for real, sorted, in the catalogue manifest's keys.
func RealSupport() []KindTech {
	out := slices.Clone(builtinReal)
	for k := range renderers {
		if !slices.Contains(out, k) {
			out = append(out, k)
		}
	}
	for i, k := range out {
		if k == (KindTech{"cdn", "varnish"}) { // the manifest keys the default CDN with an empty tech
			out[i].Tech = ""
		}
	}
	slices.SortFunc(out, func(a, b KindTech) int { return cmp.Or(cmp.Compare(a.Kind, b.Kind), cmp.Compare(a.Tech, b.Tech)) })
	return out
}

// techMissing reports a box whose kind runs for real but not with the technology its design names.
// cache_kv, connection_pooler and queue_stream keep their own flavor checks in unsupportedFields.
func techMissing(b Box) bool {
	t := techOf(b)
	if _, ok := renderers[KindTech{b.Kind, t}]; ok {
		return false
	}
	switch b.Kind {
	case "load_balancer", "bot_filter", "nosql":
		return t != defaultTech[b.Kind]
	}
	return !slices.Contains(legacyRealKinds, b.Kind) && !slices.Contains(asyncRealKinds, b.Kind) && hasRenderer(b.Kind)
}

func hasRenderer(kind string) bool {
	for k := range renderers {
		if k.Kind == kind {
			return true
		}
	}
	return false
}

// storePort is the port a store (or the pooler in front of one) listens on, for the fault proxy's upstream.
func storePort(kind, tech string) int {
	switch kind + "/" + tech {
	case "postgres/patroni":
		return 5000 // HAProxy's primary listener
	case "mysql/", "mysql/mysql":
		return 3306
	case "distributed_sql/tidb":
		return 4000
	case "distributed_sql/yugabyte", "distributed_sql/yugabytedb":
		return 5433
	case "distributed_sql/cockroachdb":
		return 26258 // SQL port; RPC is pinned to localhost:26257 (see render_dsql.go)
	case "distributed_sql/vitess":
		return 33577 // vttestserver --port 33574: MySQL is at port+3
	case "connection_pooler/proxysql":
		return 6033
	case "cache_kv/memcached":
		return 11211
	case "nosql/dynamodb":
		return dynamoPort
	}
	switch kind {
	case "queue_stream":
		return queuePort(tech)
	case "cache_kv":
		return 6379
	case "payment":
		return 8080
	}
	return 5432 // Postgres or PgBouncer
}
