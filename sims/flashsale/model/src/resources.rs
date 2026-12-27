//! FIFO server pools: checkout threads, Postgres cores, connection pools and the global gate.

use std::collections::VecDeque;

pub struct Servers {
    cap: u32,
    busy: u32,
    queue: VecDeque<u32>,
}

impl Servers {
    pub fn new(cap: u32, reserve: usize) -> Self {
        Servers {
            cap,
            busy: 0,
            queue: VecDeque::with_capacity(reserve),
        }
    }

    /// True: granted now. False: queued FIFO.
    pub fn acquire(&mut self, who: u32) -> bool {
        if self.busy < self.cap {
            self.busy += 1;
            true
        } else {
            self.queue.push_back(who);
            false
        }
    }

    /// Hands the server straight to the next waiter (returned, `busy` unchanged), or frees it.
    pub fn release(&mut self) -> Option<u32> {
        let next = self.queue.pop_front();
        if next.is_none() {
            self.busy -= 1;
        }
        next
    }

    // shortcut: O(queue); timeouts are rare, use an indexed queue if profiling says so.
    pub fn remove(&mut self, who: u32) -> bool {
        match self.queue.iter().position(|&w| w == who) {
            Some(i) => {
                self.queue.remove(i);
                true
            }
            None => false,
        }
    }

    pub fn busy(&self) -> u32 {
        self.busy
    }

    pub fn queued(&self) -> usize {
        self.queue.len()
    }

    pub fn clear(&mut self) {
        self.busy = 0;
        self.queue.clear();
    }
}

/// A store's `max_connections` (the global limit across pools), or a pooler's
/// `max_client_conn` (D10).
pub struct Gate {
    max: u32,
    open: u32,
}

impl Gate {
    pub fn new(max: u32) -> Gate {
        Gate { max, open: 0 }
    }

    pub fn try_open(&mut self) -> bool {
        if self.open < self.max {
            self.open += 1;
            true
        } else {
            false
        }
    }

    pub fn open(&self) -> u32 {
        self.open
    }

    pub fn close(&mut self, n: u32) {
        self.open = self.open.saturating_sub(n);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PoolGrant {
    /// The connection's id: its slot on the gate that opened it (D10: unique per gate).
    Granted(u32),
    Queued,
    TooManyClients,
}

pub struct Pool {
    size: u32,
    opened: u32,
    /// Idle connection ids, reused LIFO.
    idle: Vec<u32>,
    waiters: VecDeque<u32>,
}

impl Pool {
    pub fn new(size: u32, reserve: usize) -> Self {
        Pool {
            size,
            opened: 0,
            idle: Vec::with_capacity(reserve),
            waiters: VecDeque::with_capacity(reserve),
        }
    }

    pub fn acquire(&mut self, who: u32, gate: &mut Gate) -> PoolGrant {
        if let Some(conn) = self.idle.pop() {
            PoolGrant::Granted(conn)
        } else if self.opened < self.size {
            let conn = gate.open();
            if gate.try_open() {
                self.opened += 1;
                PoolGrant::Granted(conn)
            } else {
                PoolGrant::TooManyClients
            }
        } else {
            self.waiters.push_back(who);
            PoolGrant::Queued
        }
    }

    /// Hands connection `conn` to the next waiter, else it goes idle.
    pub fn release(&mut self, conn: u32) -> Option<u32> {
        let next = self.waiters.pop_front();
        if next.is_none() {
            self.idle.push(conn);
        }
        next
    }

    pub fn remove(&mut self, who: u32) -> bool {
        match self.waiters.iter().position(|&w| w == who) {
            Some(i) => {
                self.waiters.remove(i);
                true
            }
            None => false,
        }
    }

    pub fn opened(&self) -> u32 {
        self.opened
    }

    pub fn waiting(&self) -> usize {
        self.waiters.len()
    }

    pub(crate) fn idle_connections(&self) -> &[u32] {
        &self.idle
    }

    pub fn drain_waiters(&mut self) {
        self.waiters.clear();
    }

    pub fn close_all(&mut self, gate: &mut Gate) {
        gate.close(self.opened);
        self.opened = 0;
        self.idle.clear();
        self.waiters.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn servers_fifo_handoff() {
        let mut s = Servers::new(2, 8);
        assert!(s.acquire(1) && s.acquire(2) && !s.acquire(3) && !s.acquire(4));
        assert_eq!((s.busy(), s.queued()), (2, 2));
        assert_eq!(s.release(), Some(3)); // FIFO: 3 before 4, busy stays 2
        assert!(s.remove(4));
        assert!(!s.remove(4));
        assert_eq!(s.release(), None);
        assert_eq!(s.release(), None);
        assert_eq!(s.busy(), 0);
    }

    #[test]
    fn pool_opens_lazily_through_gate() {
        let mut gate = Gate { max: 3, open: 0 };
        let (mut a, mut b) = (Pool::new(2, 4), Pool::new(2, 4));
        assert_eq!(a.acquire(1, &mut gate), PoolGrant::Granted(0));
        assert_eq!(a.acquire(2, &mut gate), PoolGrant::Granted(1));
        assert_eq!(a.acquire(3, &mut gate), PoolGrant::Queued); // pool full, never TooManyClients
        assert_eq!(b.acquire(4, &mut gate), PoolGrant::Granted(2)); // ids are gate slots
        assert_eq!(b.acquire(5, &mut gate), PoolGrant::TooManyClients); // gate full (3/3)
        assert_eq!((a.waiting(), a.opened()), (1, 2));
        assert_eq!(a.release(0), Some(3)); // connection 0 goes to waiter 3
        assert_eq!(b.release(2), None);
        assert_eq!(b.acquire(6, &mut gate), PoolGrant::Granted(2)); // reuses the idle connection
        assert_eq!(a.release(1), None);
        assert_eq!(a.release(0), None);
        assert_eq!(a.acquire(7, &mut gate), PoolGrant::Granted(0)); // LIFO
        assert_eq!(gate.open(), 3);
    }
}
