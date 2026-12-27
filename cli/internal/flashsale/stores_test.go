package flashsale

import (
	"os"
	"path/filepath"
	"testing"
)

func TestStockLayout(t *testing.T) {
	for _, tc := range []struct {
		preset  string
		layout  Layout
		buckets int
	}{
		{"01-naive-rmw", LayoutRow, 0},
		{"02-select-for-update", LayoutRow, 0},
		{"03-optimistic-retry", LayoutRow, 0},
		{"04-conditional-update", LayoutRow, 0},
		{"05-group-commit", LayoutRow, 0},
		{"06-row-per-unit", LayoutUnits, 0},
		{"07-bucketed", LayoutBuckets, 8},
		{"08-redis-queue", LayoutKV, 0},
	} {
		t.Run(tc.preset, func(t *testing.T) {
			raw, err := os.ReadFile(filepath.Join("../../../testdata/flashsale/presets", tc.preset+".json"))
			if err != nil {
				t.Fatal(err)
			}
			design, err := ParseDesign(raw)
			if err != nil {
				t.Fatal(err)
			}
			if layout, buckets := StockLayout(design); layout != tc.layout || buckets != tc.buckets {
				t.Fatalf("StockLayout = %q, %d; want %q, %d", layout, buckets, tc.layout, tc.buckets)
			}
		})
	}
}
