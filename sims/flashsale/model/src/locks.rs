//! Row locks (shared/exclusive, FIFO), row versions and lost-update detection.

use std::collections::VecDeque;

use crate::entities::{Ev, Snapshot};

pub struct Row {
    pub value: i64,
    pub version: u64,
    pub last_commit_seq: u64,
    pub last_read: Option<Ev>,
    pub last_write: Option<Ev>,
    /// D12: the highest fencing token a stock statement carried to this row.
    pub max_token: u32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LockMode {
    Shared,
    Exclusive,
}

/// Row lock with shared and exclusive modes. Shared holders coexist; an exclusive request
/// waits for every other holder; grants are FIFO, so a request behind a waiter waits.
pub struct RowLock {
    holders: Vec<u32>,
    /// The mode of every current holder.
    mode: LockMode,
    queue: VecDeque<(u32, LockMode)>,
}

impl RowLock {
    pub fn new(reserve: usize) -> Self {
        RowLock {
            holders: Vec::new(),
            mode: LockMode::Exclusive,
            queue: VecDeque::with_capacity(reserve),
        }
    }

    /// An exclusive request (unit test helper).
    #[cfg(test)]
    pub fn request(&mut self, txn: u32) -> bool {
        self.request_mode(txn, LockMode::Exclusive)
    }

    /// True: granted now. False: queued (see `enqueue`).
    #[cfg(test)]
    pub fn request_mode(&mut self, txn: u32, mode: LockMode) -> bool {
        self.try_grant(txn, mode) || {
            self.enqueue(txn, mode);
            false
        }
    }

    /// Grants now if it fits, else changes nothing. A holder asking again is granted unless it
    /// upgrades to exclusive beside other holders; a sole shared holder upgrades at once.
    pub fn try_grant(&mut self, txn: u32, mode: LockMode) -> bool {
        let held = self.holders.contains(&txn);
        if held && (mode == LockMode::Shared || self.mode == LockMode::Exclusive) {
            return true;
        }
        if (held || self.queue.is_empty()) && self.grantable(txn, mode) {
            self.grant_to(txn, mode);
            return true;
        }
        false
    }

    /// Queues a request `try_grant` refused: FIFO, except that a holder's upgrade goes first,
    /// since no later request can be granted before it anyway. D4 makes a second upgrader the
    /// deadlock victim, so at most one upgrade waits.
    pub fn enqueue(&mut self, txn: u32, mode: LockMode) {
        if self.holders.contains(&txn) {
            self.queue.push_front((txn, mode));
        } else {
            self.queue.push_back((txn, mode));
        }
    }

    fn grantable(&self, txn: u32, mode: LockMode) -> bool {
        match mode {
            _ if self.holders.is_empty() => true,
            LockMode::Shared => self.mode == LockMode::Shared,
            LockMode::Exclusive => self.holders == [txn],
        }
    }

    fn grant_to(&mut self, txn: u32, mode: LockMode) {
        if !self.holders.contains(&txn) {
            self.holders.push(txn);
        }
        if mode == LockMode::Exclusive || self.holders.len() == 1 {
            self.mode = mode;
        }
    }

    /// Drops `txn`'s hold and grants the head waiter if it now fits (returned). Releasing a
    /// lock `txn` does not hold is a no-op.
    pub fn release(&mut self, txn: u32) -> Option<u32> {
        let i = self.holders.iter().position(|&h| h == txn);
        debug_assert!(i.is_some(), "released a lock the txn does not hold");
        self.holders.remove(i?);
        self.grant()
    }

    /// Grants the head waiter if it fits now (returned).
    /// One grant per call: callers loop until `None` to wake every fitting shared waiter.
    pub fn grant(&mut self) -> Option<u32> {
        let &(txn, mode) = self.queue.front()?;
        if !self.grantable(txn, mode) {
            return None;
        }
        self.queue.pop_front();
        self.grant_to(txn, mode);
        Some(txn)
    }

    pub fn holders_count(&self) -> usize {
        self.holders.len()
    }

    // ponytail: O(queue); timeouts are rare, use an indexed queue if profiling says so.
    pub fn cancel(&mut self, txn: u32) -> bool {
        match self.queue.iter().position(|&(w, _)| w == txn) {
            Some(i) => {
                self.queue.remove(i);
                true
            }
            None => false,
        }
    }

    pub fn holders(&self) -> &[u32] {
        &self.holders
    }

    pub fn waiters(&self) -> usize {
        self.queue.len()
    }
}

/// D4: InnoDB gap locks on a buyer's (empty) order range, `(buyer, txn)`. Gap locks never
/// conflict with each other; an insert for the buyer waits while another txn holds one.
// ponytail: a linear scan over the live gap locks; index them by buyer if pools grow past ~10k.
pub(crate) struct GapLocks {
    held: Vec<(u32, u32)>,
}

impl GapLocks {
    pub(crate) fn new(reserve: usize) -> Self {
        GapLocks {
            held: Vec::with_capacity(reserve),
        }
    }

    pub(crate) fn take(&mut self, buyer: u32, txn: u32) {
        self.held.push((buyer, txn));
    }

    /// The other txns holding a gap lock on `buyer`.
    pub(crate) fn others(&self, buyer: u32, txn: u32) -> impl Iterator<Item = u32> + '_ {
        self.held
            .iter()
            .filter(move |&&(b, t)| b == buyer && t != txn)
            .map(|&(_, t)| t)
    }

    /// Drops every gap lock of `txn`; true if it held any.
    pub(crate) fn release_txn(&mut self, txn: u32) -> bool {
        let n = self.held.len();
        self.held.retain(|&(_, t)| t != txn);
        self.held.len() != n
    }
}

/// Repeatable-read conflict: a commit wrote the row after the snapshot was taken. Any row:
/// D5 checks the unit it claimed, not the row the snapshot was read from.
pub fn rr_conflict(snapshot: &Snapshot, row: &Row) -> bool {
    row.last_commit_seq > snapshot.seq
}

pub enum Applied {
    Clean,
    /// `overwritten` is `[last_read, last_write]` of the writer whose update was lost.
    LostUpdate {
        overwritten: [Option<Ev>; 2],
    },
}

pub fn apply_write(
    row: &mut Row,
    value: i64,
    read_version: u64,
    commit_seq: u64,
    read_ev: Option<Ev>,
    write_ev: Option<Ev>,
) -> Applied {
    let lost = row.version != read_version; // computed from a version it did not read
    let overwritten = [row.last_read, row.last_write];
    row.value = value;
    row.version += 1;
    row.last_commit_seq = commit_seq;
    row.last_read = read_ev;
    row.last_write = write_ev;
    if lost {
        Applied::LostUpdate { overwritten }
    } else {
        Applied::Clean
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entities::EvKind;

    #[test]
    fn lock_is_fifo_and_cancellable() {
        let mut l = RowLock::new(4);
        assert!(l.request(1));
        assert!(!l.request(2));
        assert!(!l.request(3));
        assert_eq!(l.waiters(), 2);
        assert!(l.cancel(2));
        assert!(!l.cancel(2));
        assert_eq!(l.release(1), Some(3));
        assert_eq!(l.holders(), [3u32]);
        assert_eq!(l.release(3), None);
        assert!(l.holders().is_empty());
    }

    #[test]
    fn shared_locks_coexist_and_exclusive_waits() {
        let mut l = RowLock::new(4);
        assert!(l.request_mode(1, LockMode::Shared) && l.request_mode(2, LockMode::Shared));
        assert!(!l.request_mode(3, LockMode::Exclusive));
        assert!(!l.request_mode(4, LockMode::Shared)); // FIFO behind the waiting X
        assert_eq!((l.holders(), l.waiters()), (&[1, 2][..], 2));
    }

    #[test]
    fn upgrade_waits_ahead_of_the_queue() {
        let mut l = RowLock::new(4);
        assert!(l.request_mode(1, LockMode::Shared) && l.request_mode(2, LockMode::Shared));
        assert!(!l.request_mode(3, LockMode::Exclusive));
        assert!(!l.request_mode(1, LockMode::Exclusive)); // upgrade jumps ahead of 3
        assert_eq!(l.release(2), Some(1));
        assert_eq!(l.release(1), Some(3));
    }

    #[test]
    fn gap_locks_block_only_other_txns_of_the_buyer() {
        let mut g = GapLocks::new(4);
        g.take(7, 1);
        g.take(7, 2);
        g.take(8, 3);
        assert_eq!(g.others(7, 1).collect::<Vec<_>>(), [2]);
        assert_eq!(g.others(8, 3).count(), 0);
        assert!(g.release_txn(2) && !g.release_txn(2));
        assert_eq!(g.others(7, 1).count(), 0);
    }

    #[test]
    fn sole_sharer_upgrades_at_once() {
        let mut l = RowLock::new(1);
        assert!(l.request_mode(1, LockMode::Shared));
        assert!(l.request_mode(1, LockMode::Exclusive));
    }

    #[test]
    #[cfg(not(debug_assertions))]
    fn releasing_unheld_lock_is_a_noop() {
        let mut l = RowLock::new(1);
        l.request(1);
        assert_eq!(l.release(9), None);
        assert_eq!(l.holders(), [1u32]);
    }

    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "does not hold")]
    fn releasing_unheld_lock_asserts() {
        let mut l = RowLock::new(1);
        l.request(1);
        l.release(9);
    }

    #[test]
    fn stale_write_is_a_lost_update_with_previous_writer_events() {
        let ev = |id| {
            Some(Ev {
                id,
                t_ns: id,
                box_ix: 0,
                buyer: 0,
                attempt: 0,
                kind: EvKind::Commit,
            })
        };
        let mut r = Row {
            value: 1,
            version: 0,
            last_commit_seq: 0,
            last_read: None,
            last_write: None,
            max_token: 0,
        };
        // A read v0, wrote
        assert!(matches!(
            apply_write(&mut r, 0, 0, 1, ev(1), ev(3)),
            Applied::Clean
        ));
        // B also read v0
        match apply_write(&mut r, 0, 0, 2, ev(2), ev(4)) {
            Applied::LostUpdate { overwritten } => {
                assert_eq!(overwritten.map(|e| e.unwrap().id), [1, 3])
            }
            Applied::Clean => panic!("expected lost update"),
        }
        assert_eq!((r.value, r.version, r.last_commit_seq), (0, 2, 2));
    }

    #[test]
    fn rr_conflict_sees_commits_after_the_snapshot() {
        let row = Row {
            value: 5,
            version: 3,
            last_commit_seq: 9,
            last_read: None,
            last_write: None,
            max_token: 0,
        };
        assert!(!rr_conflict(
            &Snapshot {
                seq: 9,
                value: 5,
                version: 3,
                truth: 5
            },
            &row
        ));
        assert!(rr_conflict(
            &Snapshot {
                seq: 8,
                value: 6,
                version: 2,
                truth: 6
            },
            &row
        ));
    }
}
