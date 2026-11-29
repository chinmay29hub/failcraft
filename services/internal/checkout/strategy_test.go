package checkout

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"testing"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgconn"
)

func TestParseStrategyAndIsolation(t *testing.T) {
	for raw, want := range map[string]Strategy{
		`{"kind":"naive_rmw"}`:                  {Kind: "naive_rmw"},
		`{"kind":"select_for_update"}`:          {Kind: "select_for_update"},
		`{"kind":"optimistic","max_retries":5}`: {Kind: "optimistic", MaxRetries: 5},
		`{"kind":"conditional_update"}`:         {Kind: "conditional_update"},
	} {
		if got, err := ParseStrategy(json.RawMessage(raw)); err != nil || got != want {
			t.Errorf("ParseStrategy(%s) = %+v, %v; want %+v", raw, got, err, want)
		}
	}
	for _, raw := range []string{
		`{"kind":"pessimistic"}`,                   // unknown kind
		`{"kind":"naive_rmw","extra":1}`,           // unknown field
		`{"kind":"naive_rmw","max_retries":1}`,     // another kind's field
		`{"kind":"optimistic"}`,                    // missing max_retries
		`{"kind":"optimistic","max_retries":null}`, // not a u32
		`{"kind":"optimistic","max_retries":-1}`,   // not a u32
		`{"Kind":"naive_rmw"}`,                     // keys are case-sensitive
		`{"kind":"naive_rmw"} {}`,                  // trailing value
		`{}`, `null`, `"naive_rmw"`, ``,
	} {
		if got, err := ParseStrategy(json.RawMessage(raw)); err == nil {
			t.Errorf("ParseStrategy(%s) = %+v, want an error", raw, got)
		}
	}

	for s, want := range map[string]pgx.TxIsoLevel{
		"read_committed":  pgx.ReadCommitted,
		"repeatable_read": pgx.RepeatableRead,
		"serializable":    pgx.Serializable,
	} {
		if got, err := ParseIsolation(s); err != nil || got != want {
			t.Errorf("ParseIsolation(%q) = %q, %v; want %q", s, got, err, want)
		}
	}
	for _, s := range []string{"", "read committed", "read_uncommitted", "snapshot"} {
		if got, err := ParseIsolation(s); err == nil {
			t.Errorf("ParseIsolation(%q) = %q, want an error", s, got)
		}
	}
}

func TestCodeOf(t *testing.T) {
	pg := func(code string) error { return &pgconn.PgError{Code: code} }
	for _, c := range []struct {
		err  error
		want string
	}{
		{pg("40001"), "40001"},
		{pg("40P01"), "40001"},
		{pg("53300"), "too_many_clients"},
		{pg("23505"), "unique_violation"},
		{pg("57014"), "timeout"},
		{pg("42P01"), "internal"},
		{fmt.Errorf("commit: %w", pg("40001")), "40001"},
		{errors.Join(errors.New("dial [::1]:5432: refused"), pg("53300")), "too_many_clients"}, // pgconn joins per-address errors
		{context.DeadlineExceeded, "timeout"},
		{fmt.Errorf("acquire: %w", context.DeadlineExceeded), "timeout"},
		{context.Canceled, "internal"},
		{errors.New("boom"), "internal"},
		{errConflict, "conflict"},
	} {
		if got := codeOf(c.err); got != c.want {
			t.Errorf("codeOf(%v) = %q, want %q", c.err, got, c.want)
		}
	}
}
