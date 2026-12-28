//! D12/D13: a `cache_kv` box's single-threaded command server. Commands run FIFO on one
//! core: a plain command takes `cmd_time`, a script takes `script_time` and blocks every command
//! behind it. It serves the D12 lock commands and, as the stock store, the D13 stock commands
//! (Lua reservation, `DECR` with Memcached's clamp, the compensating script `INCR`). With
//! `replication: async` every stock write reaches each replica in write order after a lag; a
//! D21 failover promotes replica 0 and loses the acked writes it had not applied.

use std::collections::VecDeque;

use failcraft_engine_core::{Ctx, SampleNs, SimTime, Xoshiro256PlusPlus};

use crate::entities::{EvKind, NONE, Slab};
use crate::model::{Event, FlashSale};
use crate::resources::Servers;
use crate::sql::Effect;
use crate::validate::StoreCfg;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KvOp {
    /// `SET lock:<sku> <token> NX PX ttl`: takes the lock with the next token, which expires
    /// `ttl_ns` later.
    SetNx { sku: u16, ttl_ns: u64 },
    /// The compare-and-delete release script: frees the lock only if `token` still holds it.
    CompareDel { sku: u16, token: u32 },
    /// D13 `lua_reservation`: `if stock >= 1 then stock = stock - 1; return 1 else return 0`.
    Reserve { sku: u16 },
    /// D13 `kv_decr`: `DECR` returns the new value; Memcached's `decr` clamps at 0.
    Decr { sku: u16 },
    /// D13: a script `INCR` (restores, compensation, a `DECR` that went below 0).
    Incr { sku: u16 },
    /// The reconciler's `SET stock <value>` (Task 22).
    SetStock { sku: u16, value: i64 },
}

impl KvOp {
    fn sku(self) -> usize {
        match self {
            KvOp::SetNx { sku, .. }
            | KvOp::CompareDel { sku, .. }
            | KvOp::Reserve { sku }
            | KvOp::Decr { sku }
            | KvOp::Incr { sku }
            | KvOp::SetStock { sku, .. } => usize::from(sku),
        }
    }

    /// Scripts block the server for `script_time`; the rest take `cmd_time`.
    fn script(self) -> bool {
        matches!(
            self,
            KvOp::CompareDel { .. } | KvOp::Reserve { .. } | KvOp::Incr { .. }
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KvReply {
    Ok(i64),
    /// `SET NX` found the lock taken.
    Busy,
}

#[derive(Clone, Copy)]
pub(crate) struct KvCmd {
    /// The attempt the reply goes to, or `NONE` (a release nobody waits for).
    attempt: u32,
    op: KvOp,
}

/// A SKU's lock key: the holder's token (0: free) and attempt.
#[derive(Clone, Copy)]
pub(crate) struct KvLock {
    token: u32,
    attempt: u32,
}

/// D13: one async replica of the kv's stock values.
pub(crate) struct KvReplica {
    values: Vec<i64>,
    /// The last write (by `write_seq`) it applied.
    applied_seq: u64,
    /// When its latest apply happens (or happened).
    last_apply_ns: u64,
    /// `box/{kv}/replica/{r}`: the lag samples.
    stream: Xoshiro256PlusPlus,
}

/// What a test or view reads of a kv: a SKU's stock value, the writes failovers lost and the
/// commands waiting for the server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KvView {
    pub value: i64,
    pub lost_writes: u64,
    pub queued: u32,
}

pub(crate) struct Kv {
    /// One core: the kv is single-threaded.
    server: Servers,
    cmds: Slab<KvCmd>,
    /// Sync replication: replies waiting for the replicas' ack, `(attempt, reply)`.
    acks: Slab<(u32, KvReply)>,
    /// `box/{kv}/kv`: command and script times.
    stream: Xoshiro256PlusPlus,
    /// Per SKU: the stock value (D13; a lock-backend kv never touches it).
    pub(crate) values: Vec<i64>,
    /// Memcached: `decr` clamps at 0.
    memcached: bool,
    /// Per SKU: its lock key.
    locks: Vec<KvLock>,
    /// The token counter: every lock acquisition takes the next one (D12 fencing tokens).
    tokens: u32,
    replicas: Vec<KvReplica>,
    /// Stock writes so far (replicated kvs only); write `n` has seq `n`.
    write_seq: u64,
    /// `(sku, value)` of every write some replica has not applied, write `log_base` first.
    log: VecDeque<(u16, i64)>,
    log_base: u64,
    /// Acked writes failovers lost, in all.
    lost_writes: u64,
}

impl Kv {
    /// `values`: the initial stock per SKU; one replica per `replicas` stream.
    pub(crate) fn new(
        values: Vec<i64>,
        memcached: bool,
        stream: Xoshiro256PlusPlus,
        replicas: Vec<Xoshiro256PlusPlus>,
        reserve: usize,
    ) -> Kv {
        let free = KvLock {
            token: 0,
            attempt: NONE,
        };
        let log = if replicas.is_empty() { 0 } else { reserve };
        Kv {
            server: Servers::new(1, reserve),
            cmds: Slab::with_capacity(reserve),
            acks: Slab::with_capacity(0),
            stream,
            locks: vec![free; values.len()],
            memcached,
            tokens: 0,
            replicas: replicas
                .into_iter()
                .map(|stream| KvReplica {
                    values: values.clone(),
                    applied_seq: 0,
                    last_apply_ns: 0,
                    stream,
                })
                .collect(),
            values,
            write_seq: 0,
            log: VecDeque::with_capacity(log),
            log_base: 1,
            lost_writes: 0,
        }
    }

    /// Runs `op` for `attempt`. A new lock returns its token (the caller schedules its
    /// expiry).
    fn exec(&mut self, attempt: u32, op: KvOp) -> (KvReply, Option<u32>) {
        let sku = op.sku();
        match op {
            KvOp::SetNx { .. } => {
                let lock = &mut self.locks[sku];
                if lock.token != 0 {
                    return (KvReply::Busy, None);
                }
                self.tokens += 1;
                *lock = KvLock {
                    token: self.tokens,
                    attempt,
                };
                (KvReply::Ok(i64::from(self.tokens)), Some(self.tokens))
            }
            KvOp::CompareDel { token, .. } => {
                let lock = &mut self.locks[sku];
                // a stale token (the lock expired, maybe retaken) deletes nothing
                if token == 0 || lock.token != token {
                    return (KvReply::Ok(0), None);
                }
                lock.token = 0;
                (KvReply::Ok(1), None)
            }
            KvOp::Reserve { .. } => {
                let v = &mut self.values[sku];
                let won = *v >= 1;
                *v -= i64::from(won);
                (KvReply::Ok(i64::from(won)), None)
            }
            KvOp::Decr { .. } => {
                let v = &mut self.values[sku];
                *v = if self.memcached {
                    (*v - 1).max(0)
                } else {
                    *v - 1
                };
                (KvReply::Ok(*v), None)
            }
            KvOp::Incr { .. } => {
                self.values[sku] += 1;
                (KvReply::Ok(self.values[sku]), None)
            }
            KvOp::SetStock { value, .. } => {
                self.values[sku] = value;
                (KvReply::Ok(value), None)
            }
        }
    }

    /// The lock holding `token` expires: `(sku, holder attempt)`, or `None` when it was
    /// released (or retaken) before.
    fn expire(&mut self, token: u32) -> Option<(usize, u32)> {
        let sku = self.locks.iter().position(|l| l.token == token)?;
        self.locks[sku].token = 0;
        Some((sku, self.locks[sku].attempt))
    }

    /// Replica `r` applies every logged write up to `seq`, in order (none when it already
    /// has: a stale event from before a failover, or one an inline apply overtook); then the
    /// log drops what every replica has applied.
    fn apply_to(&mut self, r: usize, seq: u64) {
        let rep = &mut self.replicas[r];
        while rep.applied_seq < seq {
            rep.applied_seq += 1;
            let (sku, value) = self.log[(rep.applied_seq - self.log_base) as usize];
            rep.values[usize::from(sku)] = value;
        }
        let done = self.replicas.iter().map(|r| r.applied_seq).min();
        while done.is_some_and(|d| self.log_base <= d) && self.log.pop_front().is_some() {
            self.log_base += 1;
        }
    }

    /// D21: replica 0 becomes the primary. Every write it had not applied is lost (returned);
    /// the other replicas re-sync to it, and every pending apply goes stale because each
    /// replica's `applied_seq` jumps to `write_seq` (the generation is the write sequence).
    fn failover(&mut self, now: u64) -> u64 {
        let Some(promoted) = self.replicas.first() else {
            return 0;
        };
        let lost = self.write_seq - promoted.applied_seq;
        self.values.clone_from(&promoted.values);
        for rep in &mut self.replicas {
            rep.values.clone_from(&self.values);
            rep.applied_seq = self.write_seq;
            rep.last_apply_ns = now;
        }
        self.log.clear();
        self.log_base = self.write_seq + 1;
        self.lost_writes += lost;
        lost
    }
}

impl FlashSale {
    fn kv_mut(&mut self, kv: usize) -> &mut Kv {
        self.kvs[kv]
            .as_mut()
            .expect("validation sends kv commands to cache_kv stores only")
    }

    /// The stock store is a `cache_kv` (D13): the kv holds the stock, the order store the orders.
    pub(crate) fn kv_stock(&self) -> bool {
        matches!(
            self.topo.stores[self.topo.stock_store].cfg,
            StoreCfg::CacheKv(_)
        )
    }

    /// The SKU's current stock value: the kv's with kv stock, else the stock rows' sum.
    pub(crate) fn stock_value(&self, sku: usize) -> i64 {
        match &self.kvs[self.topo.stock_store] {
            Some(k) => k.values[sku],
            None => self.db.stock.row_sum(sku),
        }
    }

    /// `SkuOutcome.cache_value`: the kv stock store's value, `None` without one.
    pub(crate) fn cache_value(&self, sku: usize) -> Option<i64> {
        self.kvs[self.topo.stock_store]
            .as_ref()
            .map(|k| k.values[sku])
    }

    /// Kv `kv` (an index into `topo.stores`, a `cache_kv`): SKU `sku`'s value, the writes its
    /// failovers lost and the commands waiting.
    pub fn kv_view(&self, kv: usize, sku: usize) -> KvView {
        let k = self.kvs[kv]
            .as_ref()
            .expect("kv_view needs a cache_kv store");
        KvView {
            value: k.values[sku],
            lost_writes: k.lost_writes,
            queued: k.server.queued() as u32,
        }
    }

    /// `queue_depth{box=<kv>}`: commands waiting for the server.
    fn kv_gauge(&mut self, ctx: &mut Ctx<Event>, kv: usize) {
        let queued = self.kv_mut(kv).server.queued() as f64;
        ctx.metrics
            .set_gauge(self.hd().stores[kv].queue_depth, queued);
    }

    /// Sends `op` for attempt `a` (`NONE`: no reply) to kv `kv` (an index into `topo.stores`).
    /// The reply comes back as `Effect::KvReply`.
    pub(crate) fn kv_send(&mut self, ctx: &mut Ctx<Event>, kv: usize, a: u32, op: KvOp) {
        let k = self.kv_mut(kv);
        let cmd = k.cmds.insert(KvCmd { attempt: a, op });
        if k.server.acquire(cmd) {
            self.kv_start(ctx, kv, cmd);
        }
        self.kv_gauge(ctx, kv);
    }

    fn kv_start(&mut self, ctx: &mut Ctx<Event>, kv: usize, cmd: u32) {
        let StoreCfg::CacheKv(cfg) = &self.topo.stores[kv].cfg else {
            unreachable!("only cache_kv stores have a kv server")
        };
        let k = self.kvs[kv].as_mut().expect("a cache_kv has a kv server");
        let time = if k.cmds.get(cmd).op.script() {
            &cfg.script_time
        } else {
            &cfg.cmd_time
        };
        let d = time.sample_ns(&mut k.stream);
        ctx.schedule_in(d, Event::KvDone { kv: kv as u16, cmd });
    }

    /// Command `cmd` finished: it takes effect (a stock write replicates), the next command
    /// starts and the reply goes out.
    pub(crate) fn kv_done(&mut self, ctx: &mut Ctx<Event>, kv: usize, cmd: u32) {
        let k = self.kv_mut(kv);
        let KvCmd { attempt, op } = *k.cmds.get(cmd);
        k.cmds.remove(cmd);
        let (sku, before) = (op.sku(), k.values[op.sku()]);
        let (reply, token) = k.exec(attempt, op);
        let wrote = k.values[sku] != before;
        let next = k.server.release();
        if let Some(ops) = self.hd().stores[kv]
            .kv
            .as_ref()
            .and_then(|h| h.ops.as_ref())
        {
            let counter = match (op, reply) {
                (KvOp::Reserve { .. } | KvOp::Decr { .. }, KvReply::Ok(v)) => {
                    Some(if self.kv_won(v) {
                        ops.reserved
                    } else {
                        ops.sold_out
                    })
                }
                (KvOp::Incr { .. }, _) => Some(ops.incr),
                (KvOp::SetStock { .. }, _) => Some(ops.set_stock),
                _ => None,
            };
            if let Some(counter) = counter {
                ctx.metrics.inc(counter, 1);
            }
        }
        // a won unit leaves the truth as the command runs, not when the (sync-delayed) reply lands,
        // so a sold-out read after it is not a false undersell. shortcut: a unit won by an attempt
        // killed before its reply stays out of the truth, so that strand is not flagged.
        if kv == self.topo.stock_store
            && attempt != NONE
            && matches!(op, KvOp::Reserve { .. } | KvOp::Decr { .. })
            && let KvReply::Ok(v) = reply
            && self.kv_won(v)
        {
            self.db.stock.truth[sku].true_remaining -= 1;
        }
        if let (Some(token), KvOp::SetNx { ttl_ns, .. }) = (token, op) {
            let kv = kv as u16;
            ctx.schedule_in(ttl_ns, Event::LockExpire { kv, token });
        }
        if wrote {
            self.kv_replicate(ctx, kv, sku);
            if kv == self.topo.stock_store {
                self.sku_gauges(ctx, sku);
            }
        }
        if let Some(next) = next {
            self.kv_start(ctx, kv, next);
        }
        self.kv_gauge(ctx, kv);
        if attempt == NONE {
            return;
        }
        // sync replication: the replicas hold the write already; the ack to the caller waits one
        // lag sample (the server is not blocked meanwhile, as with Redis `WAIT`)
        let sync_lag = match &self.topo.stores[kv].cfg {
            StoreCfg::CacheKv(c) if wrote && c.replication.is_sync() => {
                c.replication.parts().map(|(_, lag)| lag)
            }
            _ => None,
        };
        if let Some(lag) = sync_lag {
            let k = self.kvs[kv].as_mut().expect("a cache_kv has a kv server");
            let d = lag.sample_ns(&mut k.stream);
            let ack = k.acks.insert((attempt, reply));
            ctx.schedule_in(d, Event::KvAck { kv: kv as u16, ack });
        } else {
            self.effects.push_back(Effect::KvReply { attempt, reply });
        }
    }

    /// `KvAck`: the replicas acked a sync write; its reply goes out.
    pub(crate) fn kv_ack(&mut self, kv: usize, ack: u32) {
        let k = self.kv_mut(kv);
        let (attempt, reply) = *k.acks.get(ack);
        k.acks.remove(ack);
        self.effects.push_back(Effect::KvReply { attempt, reply });
    }

    /// D13: a stock write on a replicated kv takes the next `write_seq`; each replica applies it
    /// at `max(now + lag, its previous apply)`, so applies stay in write order. A zero-lag apply
    /// with every earlier write applied lands at once (ruling P2b-7). Replica 0's delay is the
    /// `replica_lag_ns` gauge.
    fn kv_replicate(&mut self, ctx: &mut Ctx<Event>, kv: usize, sku: usize) {
        let StoreCfg::CacheKv(cfg) = &self.topo.stores[kv].cfg else {
            unreachable!("only cache_kv stores have a kv server")
        };
        let Some((_, lag)) = cfg.replication.parts() else {
            return;
        };
        let sync = cfg.replication.is_sync();
        let gauge = self.hd().stores[kv].replica_lag;
        let now = ctx.now().as_ns();
        let k = self.kvs[kv].as_mut().expect("a cache_kv has a kv server");
        k.write_seq += 1;
        let seq = k.write_seq;
        k.log.push_back((sku as u16, k.values[sku]));
        for r in 0..k.replicas.len() {
            let rep = &mut k.replicas[r];
            // sync: the write's ack already waited for the replicas (see `kv_start`)
            let delay = if sync {
                0
            } else {
                lag.sample_ns(&mut rep.stream)
            };
            let at = now.saturating_add(delay).max(rep.last_apply_ns);
            rep.last_apply_ns = at;
            if let (0, Some(g)) = (r, gauge) {
                ctx.metrics.set_gauge(g, (at - now) as f64);
            }
            if at == now && rep.applied_seq + 1 == seq {
                k.apply_to(r, seq);
            } else {
                // shortcut: `seq` rides the event as a u32; a run would need 2^32 kv writes to
                // wrap it, far past `max_events`. Widen the event if that ever changes.
                let (kv, replica, seq) = (kv as u16, r as u16, seq as u32);
                ctx.schedule_at(SimTime(at), Event::KvReplicate { kv, replica, seq });
            }
        }
    }

    /// `KvReplicate`: replica `replica` of kv `kv` applies the writes up to `seq`.
    pub(crate) fn kv_replicate_apply(&mut self, kv: usize, replica: usize, seq: u32) {
        self.kv_mut(kv).apply_to(replica, u64::from(seq));
    }

    /// D21: a failover of kv `kv`: the values revert to replica 0's applied ones; the lost acked
    /// writes go in `failover_lost_writes_total{box}` and a `Failover { lost }` domain event.
    pub(crate) fn kv_failover(&mut self, ctx: &mut Ctx<Event>, kv: usize) {
        let now = ctx.now().as_ns();
        let lost = self.kv_mut(kv).failover(now);
        let counter = self.hd().stores[kv]
            .kv
            .as_ref()
            .expect("cache_kv stores register kv counters")
            .lost_writes;
        ctx.metrics.inc(counter, lost);
        let kv_box = self.topo.stores[kv].box_ix as u16;
        let kind = EvKind::Failover {
            lost: u32::try_from(lost).unwrap_or(u32::MAX),
        };
        self.truth.emit(now, kv_box, NONE, NONE, kind);
        if kv == self.topo.stock_store {
            for sku in 0..self.scenario.skus.len() {
                self.sku_gauges(ctx, sku);
            }
        }
    }

    /// D12: `token`'s TTL ran out. If it still holds its lock, the lock goes (`LockExpired`).
    pub(crate) fn lock_expire(&mut self, ctx: &mut Ctx<Event>, kv: usize, token: u32) {
        let Some((sku, a)) = self.kv_mut(kv).expire(token) else {
            return;
        };
        let (now, kv_box) = (ctx.now().as_ns(), self.topo.stores[kv].box_ix as u16);
        let buyer = self.attempts[a as usize].buyer;
        let kind = EvKind::LockExpired { sku: sku as u16 };
        self.truth.emit(now, kv_box, buyer, a, kind);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use failcraft_engine_core::RngStreams;

    fn kv(values: &[i64], memcached: bool, replicas: usize) -> Kv {
        let s = RngStreams::new(1);
        let reps = (0..replicas).map(|r| s.stream(&format!("r{r}"))).collect();
        Kv::new(values.to_vec(), memcached, s.stream("kv"), reps, 4)
    }

    #[test]
    fn locks_take_tokens_expire_and_ignore_stale_releases() {
        let mut kv = kv(&[5, 5], false, 0);
        let set = |sku| KvOp::SetNx { sku, ttl_ns: 1 };
        let del = |sku, token| KvOp::CompareDel { sku, token };
        assert_eq!(kv.exec(7, set(0)), (KvReply::Ok(1), Some(1)));
        assert_eq!(kv.exec(8, set(0)), (KvReply::Busy, None));
        assert_eq!(kv.exec(8, set(1)), (KvReply::Ok(2), Some(2))); // one lock per SKU
        assert_eq!(kv.expire(1), Some((0, 7)));
        assert_eq!(kv.expire(1), None); // already gone
        assert_eq!(kv.exec(9, set(0)), (KvReply::Ok(3), Some(3)));
        assert_eq!(kv.exec(7, del(0, 1)), (KvReply::Ok(0), None)); // the paused holder's stale token
        assert_eq!(kv.exec(9, set(0)), (KvReply::Busy, None)); // token 3 still holds it
        assert_eq!(kv.exec(9, del(0, 3)), (KvReply::Ok(1), None));
        assert_eq!(kv.expire(3), None); // released before its TTL
        assert_eq!(kv.exec(1, set(0)), (KvReply::Ok(4), Some(4)));
    }

    #[test]
    fn stock_commands_reserve_decrement_and_clamp() {
        let mut vk = kv(&[1], false, 0);
        let ok = |kv: &mut Kv, op| kv.exec(0, op).0;
        assert_eq!(ok(&mut vk, KvOp::Reserve { sku: 0 }), KvReply::Ok(1));
        assert_eq!(ok(&mut vk, KvOp::Reserve { sku: 0 }), KvReply::Ok(0)); // empty: no change
        assert_eq!(ok(&mut vk, KvOp::Decr { sku: 0 }), KvReply::Ok(-1)); // valkey goes negative
        assert_eq!(ok(&mut vk, KvOp::Incr { sku: 0 }), KvReply::Ok(0));
        let mut mc = kv(&[1], true, 0);
        assert_eq!(ok(&mut mc, KvOp::Decr { sku: 0 }), KvReply::Ok(0));
        assert_eq!(ok(&mut mc, KvOp::Decr { sku: 0 }), KvReply::Ok(0)); // the clamp: a "win" at 0
        assert_eq!(
            ok(&mut mc, KvOp::SetStock { sku: 0, value: 7 }),
            KvReply::Ok(7)
        );
    }

    #[test]
    fn replicas_apply_in_order_and_failover_loses_the_unapplied() {
        let mut k = kv(&[10], false, 2);
        for v in [9, 8, 7] {
            k.write_seq += 1;
            k.log.push_back((0, v));
        }
        k.apply_to(0, 2);
        k.apply_to(0, 1); // stale: already applied
        assert_eq!((k.replicas[0].values[0], k.replicas[0].applied_seq), (8, 2));
        assert_eq!(k.log.len(), 3); // replica 1 has applied nothing
        k.apply_to(1, 3);
        assert_eq!((k.log.len(), k.log_base), (1, 3)); // write 3 waits for replica 0
        k.values[0] = 7;
        assert_eq!(k.failover(5), 1); // write 3 was acked, never applied by replica 0
        assert_eq!((k.values[0], k.replicas[1].values[0]), (8, 8));
        assert!(k.log.is_empty());
        k.apply_to(0, 3); // a pending apply from before the failover goes stale
        assert_eq!((k.replicas[0].applied_seq, k.lost_writes), (3, 1));
        assert_eq!(kv(&[3], false, 0).failover(0), 0); // no replica: nothing to promote
    }
}
