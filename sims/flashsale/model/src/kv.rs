//! D12/D13: a `cache_kv` box's single-threaded command server. Commands run FIFO on one
//! core: a plain command takes `cmd_time`, a script takes `script_time` and blocks every command
//! behind it. Here it serves the D12 lock commands; Task 14 adds the stock commands.

use failcraft_engine_core::{Ctx, SampleNs, Xoshiro256PlusPlus};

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

pub(crate) struct Kv {
    /// One core: the kv is single-threaded.
    server: Servers,
    cmds: Slab<KvCmd>,
    /// `box/{kv}/kv`: command and script times.
    stream: Xoshiro256PlusPlus,
    /// Per SKU: the stock value (Task 14's kv stock).
    values: Vec<i64>,
    /// Per SKU: its lock key.
    locks: Vec<KvLock>,
    /// The token counter: every lock acquisition takes the next one (D12 fencing tokens).
    tokens: u32,
}

impl Kv {
    pub(crate) fn new(stock: &[i64], stream: Xoshiro256PlusPlus, reserve: usize) -> Kv {
        let free = KvLock {
            token: 0,
            attempt: NONE,
        };
        Kv {
            server: Servers::new(1, reserve),
            cmds: Slab::with_capacity(reserve),
            stream,
            values: stock.to_vec(),
            locks: vec![free; stock.len()],
            tokens: 0,
        }
    }

    /// Runs `op` for `attempt`. A new lock returns its token (the caller schedules its
    /// expiry).
    fn exec(&mut self, attempt: u32, op: KvOp) -> (KvReply, Option<u32>) {
        match op {
            KvOp::SetNx { sku, .. } => {
                let lock = &mut self.locks[usize::from(sku)];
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
            KvOp::CompareDel { sku, token } => {
                let lock = &mut self.locks[usize::from(sku)];
                // a stale token (the lock expired, maybe retaken) deletes nothing
                if token == 0 || lock.token != token {
                    return (KvReply::Ok(0), None);
                }
                lock.token = 0;
                (KvReply::Ok(1), None)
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
}

impl FlashSale {
    fn kv_mut(&mut self, kv: usize) -> &mut Kv {
        self.kvs[kv]
            .as_mut()
            .expect("validation links lock_backend to a cache_kv")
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
        let time = match k.cmds.get(cmd).op {
            KvOp::SetNx { .. } => &cfg.cmd_time,
            KvOp::CompareDel { .. } => &cfg.script_time,
        };
        let d = time.sample_ns(&mut k.stream);
        ctx.schedule_in(
            d,
            Event::KvDone {
                kv: kv as u16,
                cmd,
            },
        );
    }

    /// Command `cmd` finished: it takes effect, the next command starts and the reply goes out.
    pub(crate) fn kv_done(&mut self, ctx: &mut Ctx<Event>, kv: usize, cmd: u32) {
        let k = self.kv_mut(kv);
        let KvCmd { attempt, op } = *k.cmds.get(cmd);
        k.cmds.remove(cmd);
        let (reply, token) = k.exec(attempt, op);
        let next = k.server.release();
        if let (Some(token), KvOp::SetNx { ttl_ns, .. }) = (token, op) {
            let kv = kv as u16;
            ctx.schedule_in(ttl_ns, Event::LockExpire { kv, token });
        }
        if let Some(next) = next {
            self.kv_start(ctx, kv, next);
        }
        self.kv_gauge(ctx, kv);
        if attempt != NONE {
            self.effects.push_back(Effect::KvReply { attempt, reply });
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

    #[test]
    fn locks_take_tokens_expire_and_ignore_stale_releases() {
        let mut kv = Kv::new(&[5, 5], RngStreams::new(1).stream("kv"), 4);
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
}
