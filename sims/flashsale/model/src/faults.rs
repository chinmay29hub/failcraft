//! D21 / D13: scenario fault timeline (`failover`, `latency`, `down`, `pause`, `kill`, `restart`).

use failcraft_engine_core::rand_core::Rng;
use failcraft_engine_core::{Ctx, SimTime, Traceable, Xoshiro256PlusPlus};
use failcraft_schema::{AbortReason, FaultKind, Role, Rollout};

use crate::model::{Event, FlashSale, MS};
use crate::nosql::ApCopies;
use crate::validate::{AURORA_FAILOVER_MS, FaultTopo, PG_FAILOVER_MS, StoreCfg};

#[derive(Clone, Copy, Default)]
struct BoxFault {
    latency: Option<(usize, u64, u64)>,
    down: bool,
    pause: Option<(u64, u64)>,
    last_kill_ns: Option<u64>,
}

pub(crate) struct Faults {
    boxes: Vec<BoxFault>,
    streams: Vec<Option<Xoshiro256PlusPlus>>,
    /// Aerospike partition state; `Some` only when the scenario has a `partition` fault.
    pub ap: Option<ApCopies>,
    /// A drain: `(txn, seq, service left)` of each statement a pause held, to go on at the
    /// fault cut.
    pub parked: Vec<(u32, u32, u64)>,
    /// A drain: `(event, due at, service left)` of each payment call, rate-limiter backend hop
    /// or group-commit writer a pause delayed, to go on at the fault cut.
    held: Vec<(Event, u64, u64)>,
    /// `(trace key, due at)` of each held event the cut released early: its late copy is dropped.
    released: Vec<(u64, u64)>,
}

impl Faults {
    pub fn new(box_count: usize, fault_count: usize) -> Self {
        Faults {
            boxes: vec![BoxFault::default(); box_count],
            streams: vec![None; fault_count],
            ap: None,
            parked: Vec::new(),
            held: Vec::new(),
            released: Vec::new(),
        }
    }

    pub fn init(
        &mut self,
        ctx: &mut Ctx<Event>,
        faults: &[FaultTopo],
        box_ids: &[failcraft_schema::Ident],
    ) {
        for (i, ft) in faults.iter().enumerate() {
            if let (FaultKind::Partition { .. }, Some(&b)) = (&ft.kind, ft.targets.first()) {
                self.ap = Some(ApCopies::new(
                    ctx.stream(&format!("box/{}/partition", box_ids[b].as_str())),
                ));
            }
            if let FaultKind::Latency { jitter_ms, .. } = ft.kind
                && jitter_ms.unwrap_or(0) > 0
            {
                self.streams[i] = Some(ctx.stream(&format!("fault/{i}")));
            }
        }
    }

    /// What a pause of `box_ix` adds to a call it delays (part of `extra_ns`).
    pub fn pause_left(&self, box_ix: usize, now_ns: u64) -> u64 {
        match self.boxes[box_ix].pause {
            Some((_, end)) if now_ns < end => end - now_ns,
            _ => 0,
        }
    }

    /// In a drain (`drain`), keeps `ev`, scheduled `d` from `now` of which `paused` is a pause's
    /// share, for the fault cut to release early.
    pub fn hold(&mut self, drain: bool, ev: Event, now: u64, d: u64, paused: u64) {
        if drain && paused > 0 {
            self.held.push((ev, now + d, d - paused));
        }
    }

    /// True once for the late copy of an event the fault cut released early.
    pub fn was_released(&mut self, ev: &Event, now: u64) -> bool {
        if self.released.is_empty() {
            return false;
        }
        let key = (ev.trace_key(), now);
        let Some(i) = self.released.iter().position(|r| *r == key) else {
            return false;
        };
        self.released.swap_remove(i);
        true
    }

    pub fn extra_ns(&mut self, box_ix: usize, now_ns: u64) -> u64 {
        let bf = self.boxes[box_ix];
        let pause = self.pause_left(box_ix, now_ns);
        let lat = match bf.latency {
            Some((ix, lat_ns, jit_ns)) => {
                if jit_ns == 0 {
                    lat_ns
                } else {
                    let rng = self.streams[ix].as_mut().expect("fault jitter stream");
                    let span = 2 * jit_ns + 1;
                    let jit = (rng.next_u64() % span) as i64 - jit_ns as i64;
                    ((lat_ns as i64).saturating_add(jit)).max(0) as u64
                }
            }
            None => 0,
        };
        pause.saturating_add(lat)
    }

    pub fn is_down(&self, box_ix: usize) -> bool {
        self.boxes[box_ix].down
    }

    pub fn pause_len(&self, box_ix: usize, now_ns: u64) -> Option<u64> {
        self.boxes[box_ix]
            .pause
            .and_then(|(start, end)| (start <= now_ns && now_ns < end).then_some(end - start))
    }

    pub fn killed_since(&self, box_ix: usize, t_ns: u64) -> bool {
        self.boxes[box_ix].last_kill_ns.is_some_and(|k| k > t_ns)
    }
}

/// Schedules every scenario fault. `Failover` preserves P2b's `FaultFire` trace key.
/// A drain ends the faults still in effect at its fault cut (`FlashSale::cut_faults`).
pub(crate) fn schedule(ctx: &mut Ctx<Event>, faults: &[FaultTopo]) {
    for (ix, f) in faults.iter().enumerate().take(usize::from(u16::MAX) + 1) {
        let fault = ix as u16;
        match f.kind {
            FaultKind::Failover {} => {
                ctx.schedule_at(SimTime(f.at_ns), Event::FaultFire { ix: fault })
            }
            FaultKind::Latency { duration_ms, .. }
            | FaultKind::Down { duration_ms }
            | FaultKind::Partition { duration_ms }
            | FaultKind::Pause { duration_ms } => {
                ctx.schedule_at(SimTime(f.at_ns), Event::FaultStart { fault });
                ctx.schedule_at(
                    SimTime(f.at_ns + u64::from(duration_ms) * MS),
                    Event::FaultEnd { fault },
                );
            }
            FaultKind::Kill { duration_ms } => {
                ctx.schedule_at(SimTime(f.at_ns), Event::FaultStart { fault });
                if let Some(d) = duration_ms {
                    ctx.schedule_at(
                        SimTime(f.at_ns + u64::from(d) * MS),
                        Event::FaultEnd { fault },
                    );
                }
            }
            FaultKind::Restart { duration_ms } => {
                ctx.schedule_at(SimTime(f.at_ns), Event::FaultStart { fault });
                ctx.schedule_at(
                    SimTime(f.at_ns + u64::from(duration_ms.unwrap_or(0)) * MS),
                    Event::FaultEnd { fault },
                );
            }
        }
    }
}

impl FlashSale {
    /// A drain's fault cut, as the real run reverts its faults once its generator returns: every
    /// fault that started ends (chaos too), and the statements a pause held go on now.
    pub(crate) fn cut_faults(&mut self, ctx: &mut Ctx<Event>) {
        let now = ctx.now().as_ns();
        self.fault_cut_ns = now;
        for ix in 0..self.topo.faults.len().min(usize::from(u16::MAX) + 1) {
            if self.topo.faults[ix].at_ns <= now {
                self.fault_end(ctx, ix);
            }
        }
        for (txn, seq, after_ns) in std::mem::take(&mut self.faults.parked) {
            ctx.schedule_in(after_ns, Event::StmtDone { txn, seq }); // stale once its own wake ran
        }
        for (ev, at, left) in std::mem::take(&mut self.faults.held) {
            // only while its pause is still on: one that already ended keeps its due time
            if at > now + left {
                ctx.schedule_in(left, ev);
                self.faults.released.push((ev.trace_key(), at));
            }
        }
        self.cut_chaos(ctx);
        // an Argo rollout rolls back to the stable version (`set_desired` drops its new pods)
        for d in 0..self.topo.k8s.deployments.len() {
            if matches!(
                self.topo.k8s.deployments[d].cfg.rollout,
                Rollout::Canary { .. } | Rollout::BlueGreen { .. }
            ) && let Some(k8s) = &self.k8s
            {
                let desired = k8s.deps[d].desired;
                self.set_desired(ctx, d, desired);
            }
        }
    }

    /// P2b failover fault.
    pub(crate) fn fire_fault(&mut self, ctx: &mut Ctx<Event>, ix: usize) {
        if let FaultKind::Failover {} = self.topo.faults[ix].kind {
            for j in 0..self.topo.faults[ix].stores.len() {
                let kv = self.topo.faults[ix].stores[j];
                match self.topo.stores[kv].cfg {
                    StoreCfg::CacheKv(_) => self.kv_failover(ctx, kv),
                    StoreCfg::Postgres(_) => {
                        self.sql_failover(ctx, ix, kv, PG_FAILOVER_MS);
                        self.pg_promote(ctx, kv);
                    }
                    _ => self.sql_failover(ctx, ix, kv, AURORA_FAILOVER_MS),
                }
            }
        }
    }

    /// The primary is unavailable for a draw from `window` (Aurora: a reader then takes over,
    /// no acked write lost as its storage is shared; Postgres: `pg_promote` decides the loss).
    fn sql_failover(&mut self, ctx: &mut Ctx<Event>, ix: usize, store: usize, window: (u64, u64)) {
        let (lo, hi) = window;
        let ms = lo + ctx.stream(&format!("fault/{ix}/failover")).next_u64() % (hi - lo + 1);
        let b = self.topo.stores[store].box_ix;
        self.faults.boxes[b].down = true;
        self.faults.boxes[b].last_kill_ns = Some(ctx.now().as_ns());
        self.kill_store(ctx, store, AbortReason::ConnectionLost);
        ctx.schedule_in(ms * MS, Event::FaultEnd { fault: ix as u16 });
    }

    pub(crate) fn fault_start(&mut self, ctx: &mut Ctx<Event>, ix: usize) {
        if let Some(g) = self.hd().faults[ix] {
            ctx.metrics.set_gauge(g, 1.0);
        }
        let now = ctx.now().as_ns();
        let (targets, stores, at_ns, role, kind) = {
            let f = &self.topo.faults[ix];
            (
                f.targets.clone(),
                f.stores.clone(),
                f.at_ns,
                f.fault.target,
                f.kind.clone(),
            )
        };
        match kind {
            FaultKind::Latency {
                latency_ms,
                jitter_ms,
                ..
            } => {
                for b in targets {
                    self.faults.boxes[b].latency = Some((
                        ix,
                        u64::from(latency_ms) * MS,
                        u64::from(jitter_ms.unwrap_or(0)) * MS,
                    ));
                }
            }
            FaultKind::Pause { duration_ms } => {
                // shortcut: a drain's cut releases a paused payment call early but keeps the
                // timeout its pause made it miss; replay the deadline if a real run disagrees.
                let end = at_ns + u64::from(duration_ms) * MS;
                for b in targets {
                    self.faults.boxes[b].pause = Some((at_ns, end));
                }
            }
            FaultKind::Down { .. } | FaultKind::Kill { .. } => {
                for b in targets {
                    self.faults.boxes[b].down = true;
                    self.faults.boxes[b].last_kill_ns = Some(now);
                }
                for s in stores {
                    self.kill_store(ctx, s, AbortReason::ConnectionLost);
                }
            }
            FaultKind::Restart { duration_ms } => {
                let stays_down = duration_ms.is_some_and(|d| d > 0);
                for &b in &targets {
                    if stays_down {
                        self.faults.boxes[b].down = true;
                    }
                    self.faults.boxes[b].last_kill_ns = Some(now);
                }
                for s in stores {
                    self.kill_store(ctx, s, AbortReason::ConnectionLost);
                }
                if role == Role::QueueConsumer {
                    for b in targets {
                        let Some(q_ix) = self.topo.queues.iter().position(|q| q.box_ix == b) else {
                            continue;
                        };
                        let workers: Vec<(usize, u32)> = self
                            .topo
                            .workers
                            .iter()
                            .enumerate()
                            .filter(|(_, w)| w.queue == q_ix)
                            .map(|(w, wt)| (w, wt.cfg.replicas))
                            .collect();
                        for (w, reps) in workers {
                            for r in 0..reps as usize {
                                self.worker_crash(ctx, w, r);
                            }
                        }
                    }
                }
            }
            FaultKind::Partition { .. } => {
                let rows = self.db.stock.rows.iter().map(|r| r.value).collect();
                self.faults
                    .ap
                    .as_mut()
                    .expect("init opens the partition state")
                    .start(rows);
            }
            FaultKind::Failover {} => {}
        }
    }

    pub(crate) fn fault_end(&mut self, ctx: &mut Ctx<Event>, ix: usize) {
        if let Some(g) = self.hd().faults[ix] {
            ctx.metrics.set_gauge(g, 0.0);
        }
        let f = &self.topo.faults[ix];
        let at_ns = f.at_ns;
        match f.kind {
            FaultKind::Latency { .. } => {
                for &b in &f.targets {
                    if self.faults.boxes[b]
                        .latency
                        .is_some_and(|(fi, _, _)| fi == ix)
                    {
                        self.faults.boxes[b].latency = None;
                    }
                }
            }
            FaultKind::Pause { .. } => {
                for &b in &f.targets {
                    if self.faults.boxes[b].pause.is_some_and(|(s, _)| s == at_ns) {
                        self.faults.boxes[b].pause = None;
                    }
                }
            }
            FaultKind::Down { .. } | FaultKind::Kill { .. } | FaultKind::Restart { .. } => {
                for &b in &f.targets {
                    self.faults.boxes[b].down = false;
                }
            }
            FaultKind::Partition { .. } => self.heal_partition(),
            FaultKind::Failover {} => {
                // only an SQL failover schedules an end: the primary is back
                for &b in &f.targets {
                    self.faults.boxes[b].down = false;
                }
            }
        }
    }

    /// The split heals (see `ApCopies::heal`): the winning side's rows become the real ones.
    fn heal_partition(&mut self) {
        let ap = self
            .faults
            .ap
            .as_mut()
            .expect("init opens the partition state");
        let Some((winner, lost)) = ap.heal() else {
            return;
        };
        if let Some(rows) = winner {
            self.db.stock.set_rows(&rows);
        }
        self.db.stock.truth[0].lost_updates += u64::from(lost);
    }
}
