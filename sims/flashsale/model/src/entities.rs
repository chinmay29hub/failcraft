//! Entities, compact events and the id-addressed slab. Everything is addressed by `u32` ids.

use failcraft_engine_core::Xoshiro256PlusPlus;
use failcraft_schema::{AbortReason, PaymentEvent, RejectReason};

use crate::payment::Caller;

pub const NONE: u32 = u32::MAX;

/// Free-list slab: `insert` reuses removed ids.
pub struct Slab<T> {
    items: Vec<T>,
    free: Vec<u32>,
    live: Vec<bool>,
}

impl<T> Slab<T> {
    pub fn with_capacity(n: usize) -> Self {
        Slab {
            items: Vec::with_capacity(n),
            free: Vec::with_capacity(n),
            live: Vec::with_capacity(n),
        }
    }

    pub fn insert(&mut self, t: T) -> u32 {
        if let Some(id) = self.free.pop() {
            self.items[id as usize] = t;
            self.live[id as usize] = true;
            id
        } else {
            self.items.push(t);
            self.live.push(true);
            (self.items.len() - 1) as u32
        }
    }

    pub fn get(&self, id: u32) -> &T {
        &self.items[id as usize]
    }

    pub fn get_mut(&mut self, id: u32) -> &mut T {
        &mut self.items[id as usize]
    }

    pub fn is_live(&self, id: u32) -> bool {
        self.live.get(id as usize).copied().unwrap_or(false)
    }

    pub fn capacity_len(&self) -> u32 {
        self.items.len() as u32
    }

    /// The slot keeps its old value until reused; callers must not read a removed id.
    pub fn remove(&mut self, id: u32) {
        self.free.push(id);
        self.live[id as usize] = false;
    }

    /// A cancelled job can still have payment callbacks addressed to its old ID.
    pub(crate) fn retire(&mut self, id: u32) {
        self.live[id as usize] = false;
    }

    /// Every live item, in id order.
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.items
            .iter()
            .zip(&self.live)
            .filter_map(|(t, &l)| l.then_some(t))
    }

    #[cfg(test)]
    pub fn len_live(&self) -> usize {
        self.items.len() - self.free.len()
    }
}

#[derive(Clone, Copy)]
pub struct Ev {
    pub id: u64,
    pub t_ns: u64,
    pub box_ix: u16,
    pub buyer: u32,
    pub attempt: u32,
    pub kind: EvKind,
}

#[derive(Clone, Copy)]
pub struct Snapshot {
    pub seq: u64,
    pub value: i64,
    pub version: u64,
    pub truth: i64,
}

/// Mirrors the schema's `DomainEventKind` without strings.
#[derive(Clone, Copy)]
pub enum EvKind {
    Arrive,
    Read {
        sku: u16,
        value: i64,
    },
    Write {
        sku: u16,
        value: i64,
    },
    LockWait {
        sku: u16,
    },
    LockAcquire {
        sku: u16,
    },
    Commit,
    Abort(AbortReason),
    OrderCreated(u32),
    PaymentCaptured,
    PaymentFailed,
    Rejected(RejectReason),
    Restored {
        sku: u16,
        value: i64,
    },
    /// D12: the kv dropped the SKU's lock at its TTL.
    LockExpired {
        sku: u16,
    },
    /// D13: a kv stock command (Lua reservation or `DECR`) ran; `value` is the kv's stock after.
    Reserved {
        sku: u16,
        value: i64,
    },
    /// D21: a kv failover lost `lost` acked writes.
    Failover {
        lost: u32,
    },
    /// D15: the provider answered pending.
    PaymentPending,
    /// D15: the provider refunded a capture.
    PaymentRefunded,
    /// D15: a webhook copy reached the caller box.
    Webhook(PaymentEvent),
    /// D20: an unpaid pending order reached `expires_ns` and was cancelled.
    Expired {
        order: u32,
    },
    /// D13/D20: reconciler repaired cached stock for `sku` to `value`.
    Reconciled {
        sku: u16,
        value: i64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Ok,
    SoldOut,
    PaymentFailed,
    LimitExceeded,
    Error,
    /// D15: the payment is pending; a business outcome (stored by idempotency, never retried).
    Pending,
    Throttled {
        retry_after_ms: u32,
    },
    Blocked,
    NotSelected,
    NotStarted,
    Entered,
}

pub enum Idem {
    Free,
    /// `waiters` heads an intrusive list through `Attempt.next_waiter`.
    InFlight {
        owner: u32,
        waiters: u32,
    },
    Done(Outcome),
}

pub struct Buyer {
    pub rank: u32,
    /// From `buyer_schedule`: the k-th client retry waits `retry_backoff_ns[k - 1]`.
    pub retry_backoff_ns: Vec<u64>,
    pub double_click: bool,
    pub dc_delay_ns: u64,
    pub tries: u32,
    pub primary: u32,
    pub refreshes: u32,
    /// D2: owning identity (`i` for human `i`, first account for every account of a bot).
    pub owner: u32,
    /// D7: index into `FlashSale::bots`, or `NONE` for humans.
    pub bot: u32,
    /// Head of an intrusive list through `Order.next_for_buyer`.
    pub first_order: u32,
    pub idem: Idem,
}

pub struct Bot {
    pub first_account: u32,
    pub account_count: u32,
    pub next_account: u32,
    pub stream: Xoshiro256PlusPlus,
}

pub struct Attempt {
    pub buyer: u32,
    pub sent_ns: u64,
    pub tgen: u32,
    pub last_backoff_ns: u64,
    pub chain: u8,
    pub edge_hop: u8,
    pub replica: u32,
    /// Up to 4 LB hops for least-conn bookkeeping (validation rejects deeper chains).
    pub lb_path: [u16; 4],
    pub txn: u32,
    /// The pool connection it holds (its gate slot), while it holds one.
    pub conn: u32,
    pub order: u32,
    pub r#gen: u32, // `gen` is reserved in edition 2024
    pub db_tries: u32,
    pub opt_tries: u32,
    /// When the attempt joined its pool's wait queue (for `pool_wait_ns`).
    pub queued_ns: u64,
    pub client_done: bool,
    pub next_waiter: u32,
    /// The transaction this attempt runs (or retries) next: the purchase, then confirm or restore.
    pub phase: TxnKind,
    /// The payment call's draw: whether the provider declines. For a system attempt: its
    /// webhook or status check says declined (else captured).
    pub pay_failed: bool,
    /// D15: time the current in-flight payment call started.
    pub pay_started_ns: u64,
    /// D13: it holds a kv stock claim its order has not committed yet (released on give-up).
    pub kv_claimed: bool,
    /// D15: a webhook or status-check handler on a checkout thread: no client, no LB hop, no
    /// idempotency key; it settles `order` or refunds it.
    pub system: bool,
    /// D17: row claimed on the direct async path before an order exists.
    pub claim_row: u32,
    /// K7: server work finished (no more pod events/kills affect this attempt).
    pub server_done: bool,
    pub(crate) hop: Option<usize>,
    pub(crate) hop_try: u32,
    pub(crate) mesh_request: Option<usize>,
    pub(crate) mesh_retry: Option<usize>,
    /// Its 503 is the proxy's own circuit-breaker overflow, which Envoy never retries.
    pub(crate) mesh_overflow: bool,
    pub(crate) health_probe: Option<crate::k8s::probes::ProbeKind>,
    /// D8: the idempotency key write its current pooled autocommit txn runs, if any.
    pub(crate) key_write: Option<KeyWrite>,
    /// K5: unscaled and CPU-scaled app segment durations when running on a managed pod.
    pub app_base_ns: u64,
    pub app_scaled_ns: u64,
    pub killed: bool,
    /// Its client waits for a reply (counted in `FlashSale::awaiting`, for a drain's fault cut).
    pub awaiting: bool,
    /// Its client polls a waiting room for it (counted in `FlashSale::room_held`).
    pub room_held: bool,
}

/// D8: the checkout's key writes: the claim before the purchase, the owner's finish before it
/// answers (with that answer).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeyWrite {
    Claim,
    Finish(Outcome),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TxnKind {
    Purchase,
    Confirm,
    Restore,
}

pub struct Txn {
    pub owner: Caller,
    /// Index into `topo.stores` of the store running it.
    pub store: u16,
    /// The stock row it works on.
    pub row: u32,
    pub kind: TxnKind,
    pub step: u8,
    pub seq: u32,
    pub view: Snapshot,
    pub snapshot: Option<Snapshot>,
    pub holds_lock: bool,
    /// The held row lock is shared only (MySQL SERIALIZABLE plain reads, D4).
    pub shared: bool,
    pub wait: Wait,
    pub read: Option<(i64, u64, Ev)>,
    /// (value, read_version, event)
    pub write: Option<(i64, u64, Ev)>,
    pub observed_truth: i64,
    pub order: u32,
    pub submitted_ns: u64,
    pub in_service: bool,
    /// The naive per-user count reached the limit: the txn commits with no order.
    pub limit_exceeded: bool,
    /// D6: bucket probes done (empty buckets passed); D12: `SET NX` tries the kv refused.
    pub probe: u16,
    /// D8: the node whose core the current statement holds or awaits (0 on one-node stores).
    pub node: u16,
    /// D9: a timed-out CAS left queued after its client got `cas_timeout`. It is detached from
    /// its attempt and freed when its write applies.
    pub orphan: bool,
    /// D10: the pooler server connection it holds, or `NONE` (no pooler, or still waiting).
    pub server: u32,
    /// D12: the kv lock token it holds (0: none); with fencing, its stock statements carry it.
    pub token: u32,
    /// D12: it holds its SKU's advisory lock.
    pub advisory: bool,
    /// D12: the outcome of its commit while a post-commit step (the kv release or the session
    /// unlock) still runs.
    pub committed: Option<Outcome>,
    /// D17: a direct-path purchase won and claimed a unit without inserting an order.
    pub claimed: bool,
    /// D18: an idempotent worker insert hit an existing order key (`ON CONFLICT DO NOTHING`).
    pub deduped: bool,
    /// D19: running the `InsertOutbox` step after `InsertOrder`/`PutOrder`.
    pub outbox: bool,
    /// Aerospike partition: it writes the side-1 copy of its row.
    pub shadow: bool,
}

/// What a txn's current statement waits for besides a CPU core.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Wait {
    None,
    /// The statement has not reached the store.
    Network,
    /// Queued on its row lock.
    Row,
    /// D4: `InsertOrder` waiting for other txns' gap locks on its buyer.
    Gap,
    /// D4: the pre-wait deadlock check, a CPU service of this many ns.
    Check(u64),
    /// D7: parked in its SKU's group-commit queue.
    Batch,
    /// D9: queued behind another write to its NoSQL stock item.
    Item,
    /// D12: queued on its SKU's advisory lock.
    Advisory,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum OrderStatus {
    Uncommitted,
    Pending,
    Confirmed,
    Cancelled,
    Aborted,
}

pub struct Order {
    pub buyer: u32,
    pub key: u32,
    pub sku: u16,
    /// The stock row the purchase claimed.
    pub row: u32,
    pub status: OrderStatus,
    pub needs_payment: bool,
    pub commit_seq: u64,
    pub created_ev: Ev,
    pub capture_ev: Option<Ev>,
    pub captures: u8,
    pub refunds: u8,
    pub next_for_buyer: u32,
    /// D15: the confirm or restore started for it (it always lands), so a second settlement,
    /// a duplicate webhook say, sees the order as taken.
    pub settling: Option<TxnKind>,
    /// D15: its payment (index into `FlashSale::payments`), `NONE` before the first call.
    pub payment: u32,
    /// D20: reservation expiry time in ns (set at purchase commit for `needs_payment` orders).
    pub expires_ns: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slab_reuses_ids() {
        let mut s: Slab<u8> = Slab::with_capacity(4);
        let (a, b) = (s.insert(1), s.insert(2));
        s.remove(a);
        assert_eq!(s.insert(3), a);
        assert_eq!(*s.get(b), 2);
        assert_eq!(s.len_live(), 2);
        s.remove(b);
        assert_eq!(s.iter().copied().collect::<Vec<_>>(), [3]);
    }
}
