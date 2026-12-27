package checkout

import (
	"database/sql"
	"encoding/json"
	"fmt"

	"github.com/jackc/pgx/v5"
)

// Strategy is the store box's stock strategy and its strategy-specific settings.
type Strategy struct {
	Kind       string
	MaxRetries uint32
	MaxBatch   uint32
	MaxWaitUS  uint32
	Buckets    uint32
	Probes     uint32
	OnEmpty    string
	OnZero     string // kv_decr on Memcached: "success" (default) or "sold_out"
}

// ParseStrategy reads StockStrategy JSON with exact keys and settings for each kind.
func ParseStrategy(raw json.RawMessage) (Strategy, error) {
	var m map[string]json.RawMessage
	if err := json.Unmarshal(raw, &m); err != nil {
		return Strategy{}, fmt.Errorf("strategy: %w", err)
	}
	var s Strategy
	if err := json.Unmarshal(m["kind"], &s.Kind); err != nil {
		return Strategy{}, fmt.Errorf("strategy kind: %w", err)
	}
	delete(m, "kind")
	type uintField struct {
		name string
		dest *uint32
	}
	var fields []uintField
	switch s.Kind {
	case "naive_rmw", "select_for_update", "conditional_update", "lua_reservation":
	case "kv_decr":
		s.OnZero = "success"
		if raw, ok := m["on_zero"]; ok {
			if err := json.Unmarshal(raw, &s.OnZero); err != nil || (s.OnZero != "success" && s.OnZero != "sold_out") {
				return Strategy{}, fmt.Errorf("strategy %s: on_zero must be success or sold_out", s.Kind)
			}
			delete(m, "on_zero")
		}
	case "optimistic":
		fields = []uintField{{"max_retries", &s.MaxRetries}}
	case "group_commit":
		fields = []uintField{{"max_batch", &s.MaxBatch}, {"max_wait_us", &s.MaxWaitUS}}
	case "bucketed":
		fields = []uintField{{"buckets", &s.Buckets}, {"probes", &s.Probes}}
	case "row_per_unit":
		if err := json.Unmarshal(m["on_empty"], &s.OnEmpty); err != nil || (s.OnEmpty != "sold_out" && s.OnEmpty != "wait_locked") {
			return Strategy{}, fmt.Errorf("strategy %s: on_empty must be sold_out or wait_locked", s.Kind)
		}
		delete(m, "on_empty")
	case "redis_lock", "advisory_lock":
		return Strategy{}, laterStrategy(s.Kind)
	default:
		return Strategy{}, fmt.Errorf("unknown strategy kind %q", s.Kind)
	}
	for _, f := range fields {
		var n *uint32
		if err := json.Unmarshal(m[f.name], &n); err != nil || n == nil {
			return Strategy{}, fmt.Errorf("strategy %s: %s must be a u32, got %q", s.Kind, f.name, m[f.name])
		}
		*f.dest = *n
		delete(m, f.name)
	}
	for k := range m {
		return Strategy{}, fmt.Errorf("strategy %s: unknown field %q", s.Kind, k)
	}
	switch {
	case s.Kind == "group_commit" && (s.MaxBatch == 0 || s.MaxBatch > 4096):
		return Strategy{}, fmt.Errorf("strategy %s: max_batch must be in 1..4096", s.Kind)
	case s.Kind == "bucketed" && (s.Buckets == 0 || s.Buckets > 1024):
		return Strategy{}, fmt.Errorf("strategy %s: buckets must be in 1..1024", s.Kind)
	case s.Kind == "bucketed" && s.Probes == 0:
		return Strategy{}, fmt.Errorf("strategy %s: probes must be positive", s.Kind)
	case s.Kind == "bucketed" && s.Probes > s.Buckets:
		return Strategy{}, fmt.Errorf("strategy %s: probes must be ≤ buckets", s.Kind)
	}
	return s, nil
}

func laterStrategy(kind string) error {
	return fmt.Errorf("strategy %s runs for real in a later phase", kind)
}

// ParseIsolation maps the postgres box's isolation onto pgx.
func ParseIsolation(s string) (pgx.TxIsoLevel, error) {
	switch s {
	case "read_committed":
		return pgx.ReadCommitted, nil
	case "repeatable_read":
		return pgx.RepeatableRead, nil
	case "serializable":
		return pgx.Serializable, nil
	}
	return "", fmt.Errorf("unknown isolation %q", s)
}

// ParseSQLIsolation maps the store box's isolation onto database/sql (the MySQL dialect).
func ParseSQLIsolation(s string) (sql.IsolationLevel, error) {
	switch s {
	case "read_committed":
		return sql.LevelReadCommitted, nil
	case "repeatable_read":
		return sql.LevelRepeatableRead, nil
	case "serializable":
		return sql.LevelSerializable, nil
	}
	return 0, fmt.Errorf("unknown isolation %q", s)
}
