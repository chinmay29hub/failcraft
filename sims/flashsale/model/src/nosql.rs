//! D9 NoSQL state: DynamoDB's per-item token buckets and the per-row FIFO that serializes a
//! NoSQL store's stock writes (DynamoDB's item queue, Cassandra's LWT queue).

use std::collections::VecDeque;

use failcraft_engine_core::Xoshiro256PlusPlus;
use failcraft_engine_core::rand_core::Rng;

/// Nanoseconds per second.
const S: u64 = 1_000_000_000;

/// DynamoDB: one token bucket per stock row of `rate` writes/s, burst `rate`, starting full.
pub(crate) struct ItemBuckets {
    tokens_milli: Vec<u64>,
    last_ns: Vec<u64>,
    rate: u32,
}

impl ItemBuckets {
    pub(crate) fn new(rows: usize, rate: u32) -> Self {
        ItemBuckets {
            tokens_milli: vec![u64::from(rate) * 1000; rows],
            last_ns: vec![0; rows],
            rate,
        }
    }

    /// Refills `row`'s bucket up to `now`, then takes one token if it has one.
    pub(crate) fn take(&mut self, row: u32, now: u64) -> bool {
        let (r, rate) = (row as usize, u64::from(self.rate));
        let cap = rate * 1000;
        // a full second refills any bucket, so the product stays far below u64::MAX
        let elapsed = (now - self.last_ns[r]).min(S);
        let added = elapsed * rate / 1_000_000; // milli-tokens
        let tokens = &mut self.tokens_milli[r];
        if *tokens + added >= cap {
            *tokens = cap;
            self.last_ns[r] = now;
        } else {
            *tokens += added;
            // keep the unrefilled remainder of `elapsed`, so frequent takes still refill
            self.last_ns[r] += added * 1_000_000 / rate;
        }
        if *tokens < 1000 {
            return false;
        }
        *tokens -= 1000;
        true
    }
}

/// Per stock row, the FIFO of txns whose write applies there; the head is in service.
pub(crate) struct LwtQueue {
    per_row: Vec<VecDeque<u32>>,
    /// Entries behind a head, over every row.
    waiting: usize,
}

impl LwtQueue {
    /// Row 0 reserves `waiters` (the hot row); the others grow on demand.
    pub(crate) fn new(rows: usize, waiters: usize) -> Self {
        LwtQueue {
            per_row: (0..rows)
                .map(|i| VecDeque::with_capacity(if i == 0 { waiters } else { 0 }))
                .collect(),
            waiting: 0,
        }
    }

    /// Queues `t` on `row`; true when it is the head (its write starts now).
    pub(crate) fn push(&mut self, row: u32, t: u32) -> bool {
        let q = &mut self.per_row[row as usize];
        q.push_back(t);
        self.waiting += usize::from(q.len() > 1);
        q.len() == 1
    }

    /// The head's write is done: the next head (its write starts now), if any.
    pub(crate) fn pop(&mut self, row: u32) -> Option<u32> {
        let q = &mut self.per_row[row as usize];
        q.pop_front();
        let next = q.front().copied();
        self.waiting -= usize::from(next.is_some());
        next
    }

    // ponytail: O(queue); timeouts are rare, use an indexed queue if profiling says so.
    pub(crate) fn remove(&mut self, row: u32, t: u32) {
        let q = &mut self.per_row[row as usize];
        // never the head: it is in service, past any wait timeout
        if let Some(i) = q.iter().skip(1).position(|&w| w == t) {
            q.remove(i + 1);
            self.waiting -= 1;
        }
    }

    /// Proposals queued on `row` besides the head: its ballot contention.
    pub(crate) fn contenders(&self, row: u32) -> u32 {
        self.per_row[row as usize].len().saturating_sub(1) as u32
    }

    /// Writes waiting behind a head, over every row.
    pub(crate) fn queued(&self) -> usize {
        self.waiting
    }
}

/// Aerospike AP under a `partition` fault: the side-1 clients write a copy of the stock rows
/// taken when the split began; the other side keeps writing the real rows.
pub(crate) struct ApCopies {
    stream: Xoshiro256PlusPlus,
    shadow: Option<Vec<i64>>,
    real_writes: u32,
    shadow_writes: u32,
}

impl ApCopies {
    pub(crate) fn new(stream: Xoshiro256PlusPlus) -> Self {
        ApCopies {
            stream,
            shadow: None,
            real_writes: 0,
            shadow_writes: 0,
        }
    }

    pub(crate) fn start(&mut self, rows: Vec<i64>) {
        self.shadow = Some(rows);
        (self.real_writes, self.shadow_writes) = (0, 0);
    }

    /// True when a client drawn now sits on the side-1 copy (a fair coin); `None` without a split.
    pub(crate) fn side(&mut self) -> Option<bool> {
        self.shadow.as_ref()?;
        Some(self.stream.next_u64() & 1 == 1)
    }

    pub(crate) fn value(&self, row: usize) -> Option<i64> {
        self.shadow.as_ref().map(|s| s[row])
    }

    pub(crate) fn write(&mut self, row: usize, value: i64, shadow: bool) {
        if let Some(s) = &mut self.shadow {
            if shadow {
                s[row] = value;
                self.shadow_writes += 1;
            } else {
                self.real_writes += 1;
            }
        }
    }

    /// The split heals: last-write-wins by generation (the side with more writes). Returns the
    /// rows side 1 holds when it wins and the losing side's writes (lost updates).
    pub(crate) fn heal(&mut self) -> Option<(Option<Vec<i64>>, u32)> {
        let shadow = self.shadow.take()?;
        let lost = self.real_writes.min(self.shadow_writes);
        Some((
            (self.shadow_writes > self.real_writes).then_some(shadow),
            lost,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buckets_burst_then_refill_at_rate() {
        let mut b = ItemBuckets::new(2, 100);
        assert_eq!((0..150).filter(|_| b.take(0, 0)).count(), 100); // the burst
        assert!(b.take(1, 0)); // buckets are per row
        // 1 µs apart, 10 ms (one token) of refills accumulate instead of rounding to 0
        let refilled = (1..=20_000).filter(|i| b.take(0, i * 1000)).count();
        assert_eq!(refilled, 2);
        assert!(!b.take(0, 20_000_000));
        // a long idle period caps at the burst
        assert_eq!((0..150).filter(|_| b.take(0, 10 * S)).count(), 100);
    }

    #[test]
    fn queue_is_fifo_and_counts_contenders() {
        let mut q = LwtQueue::new(2, 4);
        assert!(q.push(0, 7) && !q.push(0, 8) && !q.push(0, 9));
        assert_eq!((q.contenders(0), q.queued()), (2, 2));
        q.remove(0, 8);
        q.remove(0, 7); // the head is in service: not removable
        assert_eq!((q.queued(), q.pop(0)), (1, Some(9)));
        assert_eq!((q.contenders(0), q.queued(), q.pop(0)), (0, 0, None));
        assert!(q.push(1, 3));
    }
}
