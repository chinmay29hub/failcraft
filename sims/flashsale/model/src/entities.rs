//! Entities, compact events and the id-addressed slab. Everything is addressed by `u32` ids.

use failcraft_engine_core::Xoshiro256PlusPlus;
use failcraft_schema::{AbortReason, RejectReason};

pub const NONE: u32 = u32::MAX;

/// Free-list slab: `insert` reuses removed ids.
pub struct Slab<T> {
    items: Vec<T>,
    free: Vec<u32>,
}

impl<T> Slab<T> {
    pub fn with_capacity(n: usize) -> Self {
        Slab {
            items: Vec::with_capacity(n),
            free: Vec::with_capacity(n),
        }
    }

    pub fn insert(&mut self, t: T) -> u32 {
        if let Some(id) = self.free.pop() {
            self.items[id as usize] = t;
            id
        } else {
            self.items.push(t);
            (self.items.len() - 1) as u32
        }
    }

    pub fn get(&self, id: u32) -> &T {
        &self.items[id as usize]
    }

    pub fn get_mut(&mut self, id: u32) -> &mut T {
        &mut self.items[id as usize]
    }

    /// The slot keeps its old value until reused; callers must not read a removed id.
    pub fn remove(&mut self, id: u32) {
        self.free.push(id);
    }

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
    Read { sku: u16, value: i64 },
    Write { sku: u16, value: i64 },
    LockWait { sku: u16 },
    LockAcquire { sku: u16 },
    Commit,
    Abort(AbortReason),
    OrderCreated(u32),
    PaymentCaptured,
    PaymentFailed,
    Rejected(RejectReason),
    Restored { sku: u16, value: i64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Ok,
    SoldOut,
    PaymentFailed,
    LimitExceeded,
    Error,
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
    pub stream: Xoshiro256PlusPlus,
    pub double_click: bool,
    pub dc_delay_ns: u64,
    pub tries: u32,
    pub primary: u32,
    pub done: bool,
    /// Head of an intrusive list through `Order.next_for_buyer`.
    pub first_order: u32,
    pub idem: Idem,
}

pub struct Attempt {
    pub buyer: u32,
    pub try_no: u32,
    pub double_click: bool,
    pub sent_ns: u64,
    pub replica: u32,
    /// Up to 4 LB hops for least-conn bookkeeping (validation rejects deeper chains).
    pub lb_path: [u16; 4],
    pub txn: u32,
    pub order: u32,
    pub r#gen: u32, // `gen` is reserved in edition 2024
    pub db_tries: u32,
    pub opt_tries: u32,
    pub client_done: bool,
    pub next_waiter: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TxnKind {
    Purchase,
    Confirm,
    Restore,
}

pub struct Txn {
    pub attempt: u32,
    pub kind: TxnKind,
    pub step: u8,
    pub seq: u32,
    pub view: Snapshot,
    pub snapshot: Option<Snapshot>,
    pub holds_lock: bool,
    pub read: Option<(i64, u64, Ev)>,
    /// (value, read_version, event)
    pub write: Option<(i64, u64, Ev)>,
    pub observed_truth: i64,
    pub order: u32,
    pub submitted_ns: u64,
    pub in_service: bool,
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
    pub status: OrderStatus,
    pub needs_payment: bool,
    pub commit_seq: u64,
    pub created_ev: Ev,
    pub capture_ev: Option<Ev>,
    pub captures: u8,
    pub next_for_buyer: u32,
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
    }
}
