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

    // ponytail: O(queue); timeouts are rare, use an indexed queue if profiling says so.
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
}

/// Postgres `max_connections`: the global limit across pools.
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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PoolGrant {
    Granted,
    Queued,
    TooManyClients,
}

pub struct Pool {
    size: u32,
    opened: u32,
    idle: u32,
    waiters: VecDeque<u32>,
}

impl Pool {
    pub fn new(size: u32, reserve: usize) -> Self {
        Pool {
            size,
            opened: 0,
            idle: 0,
            waiters: VecDeque::with_capacity(reserve),
        }
    }

    pub fn acquire(&mut self, who: u32, gate: &mut Gate) -> PoolGrant {
        if self.idle > 0 {
            self.idle -= 1;
            PoolGrant::Granted
        } else if self.opened < self.size {
            if gate.try_open() {
                self.opened += 1;
                PoolGrant::Granted
            } else {
                PoolGrant::TooManyClients
            }
        } else {
            self.waiters.push_back(who);
            PoolGrant::Queued
        }
    }

    /// Hands the connection to the next waiter, else it goes idle.
    pub fn release(&mut self) -> Option<u32> {
        let next = self.waiters.pop_front();
        if next.is_none() {
            self.idle += 1;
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

    pub fn in_use(&self) -> u32 {
        self.opened - self.idle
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
        assert_eq!(a.acquire(1, &mut gate), PoolGrant::Granted);
        assert_eq!(a.acquire(2, &mut gate), PoolGrant::Granted);
        assert_eq!(a.acquire(3, &mut gate), PoolGrant::Queued); // pool full, never TooManyClients
        assert_eq!(b.acquire(4, &mut gate), PoolGrant::Granted);
        assert_eq!(b.acquire(5, &mut gate), PoolGrant::TooManyClients); // gate full (3/3)
        assert_eq!(a.release(), Some(3));
        assert_eq!(b.release(), None);
        assert_eq!(b.acquire(6, &mut gate), PoolGrant::Granted); // reuses the idle connection
        assert_eq!(gate.open(), 3);
    }
}
