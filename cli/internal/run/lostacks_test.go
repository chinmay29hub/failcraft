package run

import (
	"testing"

	"github.com/chinmay29hub/failcraft/cli/internal/engine"
)

func TestFoldLostAcks(t *testing.T) {
	id := func(v uint64) *uint64 { return &v }
	ledger := []engine.LedgerEntry{
		{Req: 1, Key: "a", Outcome: engine.OutcomeOK, Order: id(1)},             // kept
		{Req: 2, Key: "b", Outcome: engine.OutcomeOK, Order: id(2), DoneNs: 9},  // lost: failover dropped it
		{Req: 3, Key: "b", Outcome: engine.OutcomeOK, Order: id(2), Attempt: 1}, // same key: one lost order, not two
		{Req: 4, Key: "c", Outcome: engine.OutcomeSoldOut},                      // never acknowledged
	}
	skus := map[uint64]string{1: "s", 2: "s", 3: "s"}
	db := engine.DbSnapshot{Orders: []engine.OrderRow{{ID: 1, Key: "a", Status: "confirmed"}, {ID: 2, Key: "z"}}} // id 2 reused
	pays := []engine.PaymentRecord{{ID: "p", Order: 2, Key: "b", Status: "captured"}, {ID: "q", Order: 2, Key: "z"}}
	got, gotPays := foldLostAcks(db, pays, ledger, skus)
	if len(got.Orders) != 3 || got.Orders[2].Key != "b" || got.Orders[2].Status != "confirmed" || got.Orders[2].ID != 3 {
		t.Fatalf("orders: %+v", got.Orders)
	}
	if len(db.Orders) != 2 || pays[0].Order != 2 {
		t.Fatal("inputs were modified")
	}
	if gotPays[0].Order != 3 || gotPays[1].Order != 2 {
		t.Fatalf("payments: %+v", gotPays)
	}
	if same, _ := foldLostAcks(got, gotPays, ledger, skus); len(same.Orders) != 3 {
		t.Fatal("a second fold added orders")
	}
}
