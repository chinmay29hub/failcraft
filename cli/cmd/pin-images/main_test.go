package main

import (
	"context"
	"encoding/json"
	"os"
	"path/filepath"
	"testing"

	"github.com/chinmay29hub/failcraft/cli/internal/images"
)

func TestPinRoundTripsOptIn(t *testing.T) {
	dir := t.TempDir()
	path := filepath.Join(dir, "images.json")
	in := images.Table{
		"dev": {
			DevRef:  "svc:dev",
			License: "MIT",
		},
		"crdb": {
			Tag:     "cockroachdb/cockroach:v25.1",
			Ref:     "cockroachdb/cockroach:v25.1@sha256:aa",
			License: "BSL",
			OptIn:   "license: CockroachDB Software License (source-available)",
			Sizes:   map[string]int64{"linux/amd64": 100},
		},
	}
	raw, err := json.MarshalIndent(in, "", "  ")
	if err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(path, raw, 0o600); err != nil {
		t.Fatal(err)
	}

	// Selecting the dev-only entry skips network resolution while round-tripping the full Table.
	if err := pin(context.Background(), path, "dev"); err != nil {
		t.Fatal(err)
	}

	gotBytes, err := os.ReadFile(path) //nolint:gosec // temp file created by this test in t.TempDir()
	if err != nil {
		t.Fatal(err)
	}
	var got images.Table
	if err := json.Unmarshal(gotBytes, &got); err != nil {
		t.Fatal(err)
	}
	if got["crdb"].OptIn != in["crdb"].OptIn {
		t.Fatalf("opt_in lost during pin round-trip: got %q, want %q", got["crdb"].OptIn, in["crdb"].OptIn)
	}
}
