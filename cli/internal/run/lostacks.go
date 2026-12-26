package run

import (
	"math"

	"github.com/chinmay29hub/failcraft/cli/internal/engine"
)

// foldLostAcks adds, as confirmed orders, the requests the client was told succeeded whose order the final
// database no longer has (an async Postgres failover drops them). This is what the model does: the buyers hold
// acknowledged orders, so the oversold check counts them against the stock even though the promoted replica
// never saw them. An order is identified by its idempotency key, not its id: the new primary may reuse an id.
// A captured payment for a lost order is re-pointed at the added order, so payment_mismatch stays truthful.
func foldLostAcks(db engine.DbSnapshot, payments []engine.PaymentRecord, ledger []engine.LedgerEntry, skuOf map[uint64]string) (engine.DbSnapshot, []engine.PaymentRecord) {
	have := make(map[string]bool, len(db.Orders))
	next := uint64(0)
	for _, o := range db.Orders {
		have[o.Key] = true
		next = max(next, o.ID)
	}
	for _, e := range ledger {
		if e.Order != nil {
			next = max(next, *e.Order)
		}
	}
	var added []engine.OrderRow
	lostID := map[string]uint64{} // key -> id of the order added for it, and of the order the client was given
	oldID := map[string]uint64{}
	for _, e := range ledger {
		sku, ok := skuOf[e.Req]
		if !ok || e.Outcome != engine.OutcomeOK || e.Order == nil || have[e.Key] || next >= math.MaxUint32 {
			continue
		}
		have[e.Key] = true
		next++
		confirmed := e.DoneNs
		added = append(added, engine.OrderRow{ID: next, Req: e.Req, Attempt: e.Attempt, Buyer: e.Buyer, SKU: sku, Qty: 1,
			Key: e.Key, Status: "confirmed", CreatedNs: e.SentNs, ConfirmedNs: &confirmed})
		lostID[e.Key], oldID[e.Key] = next, *e.Order
	}
	if len(added) == 0 {
		return db, payments
	}
	db.Orders = append(append([]engine.OrderRow{}, db.Orders...), added...)
	out := append([]engine.PaymentRecord{}, payments...)
	for i, p := range out {
		if id, ok := lostID[p.Key]; ok && p.Order == oldID[p.Key] {
			out[i].Order = id
		}
	}
	return db, out
}
