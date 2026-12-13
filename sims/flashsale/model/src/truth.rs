//! The truth ledger: domain-event ids, a debug ring of recent events and the evidence the
//! checks need (lost updates, false sold-outs). At the end `build_summary` turns it and the
//! run state into the `FlashSaleSummary` (D11, D12) through `checks::evaluate`.

use std::collections::VecDeque;

use failcraft_engine_core::{TokenStatus, Tokens};
use failcraft_schema::{
    BoxId, DomainEvent, DomainEventKind, FlashSaleSummary, HistSummary, K8sSummary, RejectReason,
    Sku, SkuOutcome,
};

use crate::checks::{self, CheckFacts, OrderFacts, OrderState, SkuFacts, Undersold, WITNESS_CAP};
use crate::entities::{Buyer, Ev, EvKind, NONE, Order, OrderStatus, Outcome};
use crate::model::StockView;

const RING_CAP: usize = 256;

pub struct Truth {
    lost: Vec<[Option<Ev>; 4]>,
    undersold: u64,
    undersold_w: Vec<[Ev; 2]>,
    ring: VecDeque<Ev>,
    next_id: u64,
    /// Sampled request tokens for the canvas; never read by the checks or hashes.
    pub(crate) tokens: Tokens,
}

impl Truth {
    /// Reserves every vector to its cap, so recording never allocates; pushes beyond the cap
    /// are counted, not stored. `population` (the buyer count) sets the token sampling stride.
    pub fn new(population: u64) -> Truth {
        Truth {
            lost: Vec::with_capacity(WITNESS_CAP),
            undersold: 0,
            undersold_w: Vec::with_capacity(WITNESS_CAP),
            ring: VecDeque::with_capacity(RING_CAP),
            next_id: 0,
            tokens: Tokens::new(population),
        }
    }

    pub fn undersold_count(&self) -> u64 {
        self.undersold
    }

    /// Gives a domain event the next id and keeps it in the debug ring; a sampled buyer's event
    /// is also a token record (a client timeout is the attempt's final, failed record).
    pub fn emit(&mut self, t_ns: u64, box_ix: u16, buyer: u32, attempt: u32, kind: EvKind) -> Ev {
        let ev = Ev {
            id: self.next_id,
            t_ns,
            box_ix,
            buyer,
            attempt,
            kind,
        };
        self.next_id += 1;
        if self.ring.len() == RING_CAP {
            self.ring.pop_front();
        }
        self.ring.push_back(ev);
        // a system event (buyer `NONE`, e.g. a failover) is no request's token record
        if buyer != NONE && self.tokens.sampled(buyer) {
            let status = match kind {
                EvKind::Rejected(RejectReason::ClientTimeout) => TokenStatus::Failed,
                _ => TokenStatus::Moving,
            };
            self.tokens.record(t_ns, attempt, box_ix, status);
        }
        ev
    }

    /// The answer to `attempt` reached its client: the token's final record, when sampled.
    pub fn respond(
        &mut self,
        t_ns: u64,
        box_ix: u16,
        buyer: u32,
        attempt: u32,
        status: TokenStatus,
    ) {
        if self.tokens.sampled(buyer) {
            self.tokens.record(t_ns, attempt, box_ix, status);
        }
    }

    /// An oversold witness, `[read_A, read_B, write_A, write_B]`, for a lost decrement only; the
    /// SKU's `lost_updates` counter counts every lost update.
    pub fn lost_update(&mut self, w: [Option<Ev>; 4]) {
        if self.lost.len() < WITNESS_CAP {
            self.lost.push(w);
        }
    }

    /// A sold-out decision is false (an undersell) iff units were truly left when it read.
    pub fn sold_out(&mut self, observed_truth: i64, read: Ev, rejected: Ev) {
        if observed_truth > 0 {
            self.undersold += 1;
            if self.undersold_w.len() < WITNESS_CAP {
                self.undersold_w.push([read, rejected]);
            }
        }
    }

    #[allow(dead_code)] // debug ring; P3 drill-down reads it
    pub fn recent(&self) -> impl Iterator<Item = &Ev> {
        self.ring.iter()
    }
}

/// How an answered attempt's token ends.
impl From<Outcome> for TokenStatus {
    fn from(o: Outcome) -> TokenStatus {
        match o {
            // D15: pending is an accepted order whose payment settles later
            Outcome::Ok | Outcome::Pending | Outcome::Entered => TokenStatus::Ok,
            Outcome::SoldOut
            | Outcome::LimitExceeded
            | Outcome::Throttled { .. }
            | Outcome::Blocked
            | Outcome::NotSelected
            | Outcome::NotStarted => TokenStatus::Rejected,
            Outcome::PaymentFailed | Outcome::Error => TokenStatus::Failed,
        }
    }
}

/// What the summary reads at the end of the run.
pub struct SummaryInput<'a> {
    pub orders: &'a [Order],
    /// For the ranks.
    pub buyers: &'a [Buyer],
    /// The scenario's SKUs: ids, initial stock, per-user limits.
    pub skus: &'a [Sku],
    /// Per SKU: the row and the true stock.
    pub stock: Vec<StockView>,
    /// Per SKU: the kv stock store's final value (D13), `None` without one.
    pub cache_values: Vec<Option<i64>>,
    pub box_ids: &'a [BoxId],
    pub latency: HistSummary,
    pub truth: &'a Truth,
    pub k8s: Option<K8sSummary>,
}

pub fn build_summary(s: SummaryInput<'_>) -> FlashSaleSummary {
    let t = s.truth;
    let has_bots = s.buyers.iter().any(|b| b.bot != NONE);
    let facts = CheckFacts {
        skus: s
            .skus
            .iter()
            .map(|k| SkuFacts {
                initial: k.stock,
                per_user_limit: k.per_user_limit,
            })
            .collect(),
        orders: s.orders.iter().filter_map(order_facts).collect(),
        ranks: s.buyers.iter().map(|b| b.rank).collect(),
        owners: if has_bots {
            s.buyers.iter().map(|b| b.owner).collect()
        } else {
            Vec::new()
        },
        lost_updates: t
            .lost
            .iter()
            .map(|w| w.iter().flatten().map(|e| e.id).collect())
            .collect(),
        undersold: Undersold::Exact {
            count: t.undersold_count(),
            witnesses: t
                .undersold_w
                .iter()
                .map(|w| w.map(|e| e.id).to_vec())
                .collect(),
        },
        orphan_captures: Vec::new(),
    };
    let checks = checks::evaluate(&facts);

    // Every event a witness can name, by id.
    let mut known: Vec<Ev> = t
        .lost
        .iter()
        .flatten()
        .flatten()
        .chain(t.undersold_w.iter().flatten())
        .copied()
        .chain(
            s.orders
                .iter()
                .flat_map(|o| std::iter::once(o.created_ev).chain(o.capture_ev)),
        )
        .collect();
    known.sort_unstable_by_key(|e| e.id);
    known.dedup_by_key(|e| e.id);
    let mut used: Vec<u64> = checks
        .iter()
        .flat_map(|c| c.witnesses.iter().flatten().copied())
        .collect();
    used.sort_unstable();
    used.dedup();
    let witness_events = used
        .iter()
        .filter_map(|id| known.binary_search_by_key(id, |e| e.id).ok())
        .map(|i| domain_event(&known[i], s.box_ids, s.skus))
        .collect();

    FlashSaleSummary {
        checks,
        witness_events,
        skus: s
            .skus
            .iter()
            .zip(&s.stock)
            .zip(&s.cache_values)
            .map(|((k, v), &cache_value)| SkuOutcome {
                id: k.id.clone(),
                initial: k.stock,
                confirmed: v.confirmed,
                true_remaining: v.true_remaining,
                row_value: v.row_value,
                cache_value,
            })
            .collect(),
        latency: s.latency,
        k8s: s.k8s,
    }
}

/// Committed orders only: an uncommitted or aborted order never happened.
fn order_facts(o: &Order) -> Option<OrderFacts> {
    let status = match o.status {
        OrderStatus::Pending => OrderState::Pending,
        OrderStatus::Confirmed => OrderState::Confirmed,
        OrderStatus::Cancelled => OrderState::Cancelled,
        OrderStatus::Uncommitted | OrderStatus::Aborted => return None,
    };
    Some(OrderFacts {
        buyer: o.buyer,
        key: o.key,
        sku: o.sku,
        status,
        needs_payment: o.needs_payment,
        created: o.created_ev.id,
        captures: u32::from(o.captures),
        first_capture: o.capture_ev.map(|e| e.id),
        refunds: u32::from(o.refunds),
    })
}

fn domain_event(e: &Ev, box_ids: &[BoxId], skus: &[Sku]) -> DomainEvent {
    let sku = |i: u16| skus[usize::from(i)].id.clone();
    let kind = match e.kind {
        EvKind::Arrive => DomainEventKind::Arrive,
        EvKind::Read { sku: k, value } => DomainEventKind::Read { sku: sku(k), value },
        EvKind::Write { sku: k, value } => DomainEventKind::Write { sku: sku(k), value },
        EvKind::LockWait { sku: k } => DomainEventKind::LockWait { sku: sku(k) },
        EvKind::LockAcquire { sku: k } => DomainEventKind::LockAcquire { sku: sku(k) },
        EvKind::Commit => DomainEventKind::Commit,
        EvKind::Abort(reason) => DomainEventKind::Abort { reason },
        EvKind::OrderCreated(order) => DomainEventKind::OrderCreated { order },
        EvKind::PaymentCaptured => DomainEventKind::PaymentCaptured,
        EvKind::PaymentFailed => DomainEventKind::PaymentFailed,
        EvKind::Rejected(reason) => DomainEventKind::Rejected { reason },
        EvKind::Restored { sku: k, value } => DomainEventKind::Restored { sku: sku(k), value },
        EvKind::LockExpired { sku: k } => DomainEventKind::LockExpired { sku: sku(k) },
        EvKind::Reserved { sku: k, value } => DomainEventKind::Reserved { sku: sku(k), value },
        EvKind::Failover { lost } => DomainEventKind::Failover { lost },
        EvKind::PaymentPending => DomainEventKind::PaymentPending,
        EvKind::PaymentRefunded => DomainEventKind::PaymentRefunded,
        EvKind::Webhook(status) => DomainEventKind::Webhook { status },
        EvKind::Expired { order } => DomainEventKind::Expired { order },
        EvKind::Reconciled { sku: k, value } => DomainEventKind::Reconciled { sku: sku(k), value },
    };
    DomainEvent {
        id: e.id,
        t_ns: e.t_ns,
        box_id: box_ids[usize::from(e.box_ix)].clone(),
        buyer: e.buyer,
        attempt: e.attempt,
        kind,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undersell_counts_only_when_truth_positive() {
        let mut t = Truth::new(0);
        let r = t.emit(1, 0, 0, 0, EvKind::Read { sku: 0, value: 0 });
        let x = t.emit(2, 0, 0, 0, EvKind::Rejected(RejectReason::SoldOut));
        t.sold_out(0, r, x);
        t.sold_out(1, r, x);
        assert_eq!(t.undersold_count(), 1);
    }

    #[test]
    fn sampled_events_and_answers_are_token_records() {
        let mut t = Truth::new(10_000); // stride 2: buyer 1 is not sampled
        t.emit(1, 0, 0, 7, EvKind::Arrive);
        t.emit(2, 0, 1, 8, EvKind::Arrive);
        t.emit(3, 0, 0, 7, EvKind::Rejected(RejectReason::ClientTimeout));
        t.respond(4, 0, 0, 9, Outcome::SoldOut.into());
        t.respond(5, 0, 0, 9, Outcome::LimitExceeded.into());
        t.respond(6, 0, 0, 9, Outcome::Ok.into());
        t.respond(7, 0, 0, 9, Outcome::PaymentFailed.into());
        t.respond(8, 0, 0, 9, Outcome::Error.into());
        t.respond(9, 0, 1, 8, Outcome::Ok.into());
        let b = t.tokens.take_packed();
        assert_eq!(u32::from_le_bytes(b[8..12].try_into().unwrap()), 2);
        assert_eq!(&b[b.len() - 7..], &[0, 3, 2, 2, 1, 3, 3]);
    }
}
