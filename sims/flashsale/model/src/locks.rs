//! Row lock (FIFO), row versions and lost-update detection.

use std::collections::VecDeque;

use crate::entities::{Ev, NONE, Snapshot};

pub struct Row {
    pub value: i64,
    pub version: u64,
    pub last_commit_seq: u64,
    pub last_read: Option<Ev>,
    pub last_write: Option<Ev>,
}

pub struct RowLock {
    holder: u32,
    queue: VecDeque<u32>,
}

impl RowLock {
    pub fn new(reserve: usize) -> Self {
        RowLock {
            holder: NONE,
            queue: VecDeque::with_capacity(reserve),
        }
    }

    /// True: granted now. False: queued FIFO.
    pub fn request(&mut self, txn: u32) -> bool {
        if self.holder == NONE {
            self.holder = txn;
            true
        } else {
            self.queue.push_back(txn);
            false
        }
    }

    /// Hands the lock to the next waiter (returned) or frees it. Releasing a lock `txn` does
    /// not hold is a no-op.
    pub fn release(&mut self, txn: u32) -> Option<u32> {
        debug_assert_eq!(self.holder, txn, "released a lock the txn does not hold");
        if self.holder != txn {
            return None;
        }
        self.holder = self.queue.pop_front().unwrap_or(NONE);
        self.holder()
    }

    // ponytail: O(queue); timeouts are rare, use an indexed queue if profiling says so.
    pub fn cancel(&mut self, txn: u32) -> bool {
        match self.queue.iter().position(|&w| w == txn) {
            Some(i) => {
                self.queue.remove(i);
                true
            }
            None => false,
        }
    }

    pub fn holder(&self) -> Option<u32> {
        (self.holder != NONE).then_some(self.holder)
    }

    pub fn waiters(&self) -> usize {
        self.queue.len()
    }
}

/// Repeatable-read conflict: the row changed since the snapshot was taken.
pub fn rr_conflict(snapshot: &Snapshot, row: &Row) -> bool {
    row.version != snapshot.version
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
        assert_eq!(l.holder(), Some(3));
        assert_eq!(l.release(3), None);
        assert_eq!(l.holder(), None);
    }

    #[test]
    #[cfg(not(debug_assertions))]
    fn releasing_unheld_lock_is_a_noop() {
        let mut l = RowLock::new(1);
        l.request(1);
        assert_eq!(l.release(9), None);
        assert_eq!(l.holder(), Some(1));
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
    fn rr_conflict_compares_versions() {
        let row = Row {
            value: 5,
            version: 3,
            last_commit_seq: 9,
            last_read: None,
            last_write: None,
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
