//! D10: a connection pooler (PgBouncer, ProxySQL, RDS Proxy) between checkouts and their store.
//! The checkouts' client connections open through its `max_client_conn` gate; each transaction
//! then takes a server connection from its FIFO pool of `pool_size`, opened lazily through the
//! store's `max_connections` gate. Session mode keeps a client's first server connection for
//! the run; in transaction mode a ProxySQL/RDS Proxy transaction pins it with `pin_prob`.

use failcraft_engine_core::{Ctx, Xoshiro256PlusPlus, unit_f64};
use failcraft_schema::{AbortReason, PoolMode};

use crate::entities::{EvKind, NONE};
use crate::model::{Event, FlashSale, MS};
use crate::resources::{Gate, Pool, PoolGrant};

pub(crate) struct Pooler {
    pub client_gate: Gate,
    pub servers: Pool,
    pub mode: PoolMode,
    /// Client connection (its slot on `client_gate`) → the server connection it is pinned to,
    /// or `NONE`. Grows as client connections pin.
    pub pinned: Vec<u32>,
    /// `box/{pooler}/pin`: one draw per transaction that takes a server, only if `pin_prob > 0`.
    pub pin: Xoshiro256PlusPlus,
}

impl Pooler {
    pub(crate) fn new(
        max_client_conn: u32,
        pool_size: u32,
        mode: PoolMode,
        pin: Xoshiro256PlusPlus,
        reserve: usize,
    ) -> Pooler {
        Pooler {
            client_gate: Gate::new(max_client_conn),
            servers: Pool::new(pool_size, reserve),
            mode,
            pinned: Vec::with_capacity(reserve.min(max_client_conn as usize)),
            pin,
        }
    }

    fn pinned_to(&self, conn: u32) -> u32 {
        self.pinned.get(conn as usize).copied().unwrap_or(NONE)
    }

    fn pin_to(&mut self, conn: u32, server: u32) {
        let i = conn as usize;
        if i >= self.pinned.len() {
            self.pinned.resize(i + 1, NONE);
        }
        self.pinned[i] = server;
    }
}

/// A pooler's connections: server connections open, client connections open, transactions
/// waiting for a server connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PoolerView {
    pub server_open: u32,
    pub clients_open: u32,
    pub waiting: u32,
}

impl FlashSale {
    pub fn pooler_view(&self, p: usize) -> PoolerView {
        let pl = &self.poolers[p];
        PoolerView {
            server_open: pl.servers.opened(),
            clients_open: pl.client_gate.open(),
            waiting: pl.servers.waiting() as u32,
        }
    }

    /// The pooler (index into `topo.poolers`) of the checkout serving attempt `a`.
    pub(crate) fn pooler_of(&self, a: u32) -> Option<usize> {
        self.topo.checkouts[self.locate(a).0].pooler
    }

    /// `server_connections` and `client_connections` of pooler `p`.
    pub(crate) fn pooler_gauges(&self, ctx: &mut Ctx<Event>, p: usize) {
        let (pl, h) = (&self.poolers[p], &self.hd().poolers[p]);
        ctx.metrics
            .set_gauge(h.server_connections, f64::from(pl.servers.opened()));
        ctx.metrics
            .set_gauge(h.client_connections, f64::from(pl.client_gate.open()));
    }

    /// D10: txn `t` (whose checkout has a pooler) takes a server connection before its first
    /// statement. True: granted now. Queued: it waits FIFO under `db_timeout_ms` (the
    /// `PoolTimeout` path) and resumes on a release. The store's gate refusing a new server
    /// connection ends the txn with `too_many_clients`.
    pub(crate) fn server_acquire(&mut self, ctx: &mut Ctx<Event>, t: u32) -> bool {
        let a = self.db.txns.get(t).attempt;
        let p = self
            .pooler_of(a)
            .expect("only pooled checkouts take server connections");
        let conn = self.attempts[a as usize].conn;
        let pinned = self.poolers[p].pinned_to(conn);
        if pinned != NONE {
            self.server_granted(ctx, t, pinned, 0, false);
            return true;
        }
        let s = self.topo.poolers[p].upstream;
        let grant = self.poolers[p].servers.acquire(t, &mut self.gates[s]);
        self.store_gauges(ctx, s); // the store's gate may have opened a connection
        self.pooler_gauges(ctx, p);
        match grant {
            PoolGrant::Granted(server) => {
                self.server_granted(ctx, t, server, 0, true);
                true
            }
            PoolGrant::Queued => {
                let c = self.locate(a).0;
                let timeout = u64::from(self.topo.checkouts[c].cfg.db_timeout_ms) * MS;
                let at = &mut self.attempts[a as usize];
                at.queued_ns = ctx.now().as_ns();
                // a new wait: a PoolTimeout armed for the client-pool wait goes stale
                at.r#gen += 1;
                let r#gen = at.r#gen;
                ctx.schedule_in(timeout, Event::PoolTimeout { attempt: a, r#gen });
                false
            }
            PoolGrant::TooManyClients => {
                let (now, store) = (ctx.now().as_ns(), self.topo.stores[s].box_ix as u16);
                let buyer = self.attempts[a as usize].buyer;
                let kind = EvKind::Abort(AbortReason::TooManyClients);
                self.truth.emit(now, store, buyer, a, kind);
                let end = self.end_of(t, AbortReason::TooManyClients);
                self.free(ctx, t, a, end);
                false
            }
        }
    }

    /// `t` holds server connection `server` after waiting `waited` ns. A fresh grant pins it to
    /// the client connection in session mode, or with `pin_prob` in transaction mode.
    fn server_granted(
        &mut self,
        ctx: &mut Ctx<Event>,
        t: u32,
        server: u32,
        waited: u64,
        fresh: bool,
    ) {
        let a = self.db.txns.get(t).attempt;
        let p = self
            .pooler_of(a)
            .expect("only pooled checkouts take server connections");
        self.db.txns.get_mut(t).server = server;
        ctx.metrics
            .observe_ns(self.hd().poolers[p].pool_wait, waited);
        if !fresh {
            return;
        }
        let pin_prob = self.topo.poolers[p].cfg.pin_prob;
        let pl = &mut self.poolers[p];
        let pin = match pl.mode {
            PoolMode::Session => true,
            PoolMode::Transaction => pin_prob > 0.0 && unit_f64(&mut pl.pin) < pin_prob,
        };
        if pin {
            pl.pin_to(self.attempts[a as usize].conn, server);
        }
    }

    /// D10: txn `t` is ending. Its server connection goes back to the pooler, FIFO to the next
    /// waiting txn, which then runs, unless it is pinned to `t`'s client connection.
    pub(crate) fn server_release(&mut self, ctx: &mut Ctx<Event>, t: u32) {
        let txn = self.db.txns.get(t);
        let (server, a) = (txn.server, txn.attempt);
        if server == NONE {
            return;
        }
        let p = self
            .pooler_of(a)
            .expect("only pooled checkouts hold server connections");
        if self.poolers[p].pinned_to(self.attempts[a as usize].conn) == server {
            return;
        }
        self.db.txns.get_mut(t).server = NONE;
        let next = self.poolers[p].servers.release(server);
        if let Some(next) = next {
            let na = self.db.txns.get(next).attempt;
            let waited = ctx.now().as_ns() - self.attempts[na as usize].queued_ns;
            self.server_granted(ctx, next, server, waited, true);
            self.start_txn(ctx, next);
        }
    }

    /// The pool wait of attempt `a` ran out while its txn waited for a server connection: the
    /// txn ends with `Timeout` (the client connection goes back on the `Done` effect).
    pub(crate) fn server_timeout(&mut self, ctx: &mut Ctx<Event>, a: u32) {
        let t = self.attempts[a as usize].txn;
        let Some(p) = self.pooler_of(a) else { return };
        if t != NONE && self.poolers[p].servers.remove(t) {
            let end = self.end_of(t, AbortReason::Timeout);
            self.free(ctx, t, a, end);
        }
    }
}
