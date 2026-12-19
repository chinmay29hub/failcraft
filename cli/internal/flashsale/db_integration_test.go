//go:build integration

package flashsale

import (
	"testing"

	"github.com/chinmay29hub/failcraft/cli/internal/testpg"
)

func TestMigrateUpgradesExistingOrders(t *testing.T) {
	dsn := testpg.Start(t)
	conn := connectT(t, dsn)
	base, err := migrations.ReadFile("migrations/001_init.sql")
	if err != nil {
		t.Fatal(err)
	}
	mustExec(t, conn, string(base))
	mustExec(t, conn, `INSERT INTO orders (req, attempt, buyer, sku, qty, key, status)
VALUES (1, 1, 1, 'sku', 1, 'key', 'pending'), (2, 1, 1, 'sku', 1, 'key', 'pending')`)

	for range 2 {
		if err := Migrate(t.Context(), dsn, "abcdef"); err != nil {
			t.Fatal(err)
		}
	}
	var orders int
	if err := conn.QueryRow(t.Context(), "SELECT count(*) FROM orders WHERE key = 'key' AND NOT dedupe").Scan(&orders); err != nil {
		t.Fatal(err)
	}
	if orders != 2 {
		t.Fatalf("preserved %d legacy orders, want 2", orders)
	}
}
