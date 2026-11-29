package checkout

import (
	"encoding/json"
	"fmt"

	"github.com/jackc/pgx/v5"
)

// Strategy is the postgres box's stock strategy.
type Strategy struct {
	Kind       string // naive_rmw | select_for_update | optimistic | conditional_update
	MaxRetries uint32 // optimistic only
}

// ParseStrategy reads P2a's StockStrategy JSON as strictly as serde does: exact keys, no unknown
// fields, max_retries required on optimistic and rejected elsewhere.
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
	switch s.Kind {
	case "naive_rmw", "select_for_update", "conditional_update":
	case "optimistic":
		var n *uint32
		if err := json.Unmarshal(m["max_retries"], &n); err != nil || n == nil {
			return Strategy{}, fmt.Errorf("strategy optimistic: max_retries must be a u32, got %q", m["max_retries"])
		}
		s.MaxRetries = *n
		delete(m, "max_retries")
	default:
		return Strategy{}, fmt.Errorf("unknown strategy kind %q", s.Kind)
	}
	for k := range m {
		return Strategy{}, fmt.Errorf("strategy %s: unknown field %q", s.Kind, k)
	}
	return s, nil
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
