package checkout

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"strings"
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

func TestStrategyParsesNewKinds(t *testing.T) {
	for _, raw := range []string{
		`{"kind":"group_commit","max_batch":32,"max_wait_us":500}`,
		`{"kind":"group_commit","max_batch":1,"max_wait_us":0}`,
		`{"kind":"bucketed","buckets":8,"probes":1}`,
		`{"kind":"row_per_unit","on_empty":"wait_locked"}`,
		`{"kind":"lua_reservation"}`,
		`{"kind":"kv_decr"}`,
		`{"kind":"kv_decr","on_zero":"sold_out"}`,
	} {
		if _, err := ParseStrategy(json.RawMessage(raw)); err != nil {
			t.Errorf("ParseStrategy(%s): %v", raw, err)
		}
	}
	for raw, want := range map[string]string{
		`{"kind":"group_commit","max_batch":0,"max_wait_us":500}`: "max_batch must be in 1..4096",
		`{"kind":"group_commit","max_batch":32}`:                  "max_wait_us must be a u32",
		`{"kind":"bucketed","buckets":8,"probes":9}`:              "probes must be ≤ buckets",
		`{"kind":"bucketed","buckets":8,"probes":0}`:              "probes must be positive",
		`{"kind":"row_per_unit","on_empty":"nope"}`:               "on_empty must be sold_out or wait_locked",
		`{"kind":"kv_decr","on_zero":"nope"}`:                     "on_zero must be success or sold_out",
	} {
		if _, err := ParseStrategy(json.RawMessage(raw)); err == nil || !strings.Contains(err.Error(), want) {
			t.Errorf("ParseStrategy(%s) = %v, want error containing %q", raw, err, want)
		}
	}
}

func TestKVCommitFailureClassification(t *testing.T) {
	for _, tc := range []struct {
		err   error
		known bool
	}{
		{pgx.ErrTxCommitRollback, true},
		{&pgconn.PgError{Code: "40001"}, true},
		{&pgconn.PgError{Code: "23505"}, true},
		{&pgconn.PgError{Code: "40003"}, false},
		{&pgconn.PgError{Code: "57P01"}, false},
		{context.DeadlineExceeded, false},
	} {
		if known := knownCommitFailure(tc.err); known != tc.known {
			t.Errorf("knownCommitFailure(%v) = %t; want %t", tc.err, known, tc.known)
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
