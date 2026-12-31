//! Scheduler, model trait and the single-threaded deterministic engine.

use crate::{Metrics, RngStreams, SimTime, TraceHasher, splitmix64};
use failcraft_schema::{
    BucketSnapshot, MAX_DURATION_MS, RunRequest, RunSummary, SCHEMA_VERSION, Seed,
};
use rand_xoshiro::Xoshiro256PlusPlus;
use std::collections::BTreeMap;

/// Stable per-event identity folded into `result_hash` (with the event time).
///
/// The key must encode which entity the event is about (which buyer, request or box), not just
/// the event kind: if two entities could swap outcomes (say, which buyer gets the last item)
/// with kind-only keys, the hash would not change and the goldens would miss the regression.
/// Kind-only keys are enough only when the event order alone pins every entity (see the toy).
pub trait Traceable {
    fn trace_key(&self) -> u64;
}

pub trait Model {
    type Event: Traceable;
    fn init(&mut self, ctx: &mut Ctx<Self::Event>);
    fn handle(&mut self, ctx: &mut Ctx<Self::Event>, event: Self::Event);
    fn sim_summary(&self) -> serde_json::Value;
    /// Sampled token records since the last call, as a frames buffer (`crate::Tokens`); empty
    /// when the model draws no tokens or none are pending.
    fn take_tokens(&mut self) -> Vec<u8> {
        Vec::new()
    }
}

/// What a model sees: the clock, the scheduler, RNG streams and metrics.
pub struct Ctx<E> {
    now: SimTime,
    seq: u64,
    // Keyed by (time, insertion seq): iteration order is the firing order.
    queue: BTreeMap<(u64, u64), E>,
    streams: RngStreams,
    rngs: BTreeMap<String, Xoshiro256PlusPlus>,
    pub metrics: Metrics,
}

impl<E> Ctx<E> {
    fn new(seed: Seed, bucket_ns: u64) -> Self {
        Self {
            now: SimTime::ZERO,
            seq: 0,
            queue: BTreeMap::new(),
            streams: RngStreams::new(seed.0),
            rngs: BTreeMap::new(),
            metrics: Metrics::new(bucket_ns),
        }
    }

    pub fn now(&self) -> SimTime {
        self.now
    }

    /// Schedules `event` at `at`; a time in the past is clamped to `now`.
    pub fn schedule_at(&mut self, at: SimTime, event: E) {
        self.queue
            .insert((at.max(self.now).as_ns(), self.seq), event);
        self.seq += 1;
    }

    /// Schedules `event` `delay_ns` from now, saturating at `u64::MAX`.
    pub fn schedule_in(&mut self, delay_ns: u64, event: E) {
        self.schedule_at(self.now.add_ns(delay_ns), event);
    }

    /// Named RNG stream, created on first use and then continued (a map lookup per call).
    pub fn rng(&mut self, key: &str) -> &mut Xoshiro256PlusPlus {
        if !self.rngs.contains_key(key) {
            self.rngs.insert(key.to_owned(), self.streams.stream(key));
        }
        self.rngs.get_mut(key).expect("inserted above")
    }

    /// A fresh copy of stream `key` from its start: the same sequence `rng(key)` yields, but with
    /// separate state (drawing from one never advances the other). Entities that share a key draw
    /// identical numbers, so give each entity its own key (e.g. `buyer/{id}`). For hot paths: an
    /// entity takes its stream once (e.g. in `Model::init`) and owns it.
    pub fn stream(&self, key: &str) -> Xoshiro256PlusPlus {
        self.streams.stream(key)
    }
}

/// Most metric buckets a run may produce; bounds memory and the empty-bucket loop.
pub const MAX_BUCKETS: u64 = 1_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EngineOptions {
    /// Exclusive end of the run: events at `t >= end` never fire.
    pub end: SimTime,
    pub max_events: u64,
    pub bucket_ns: u64,
}

impl EngineOptions {
    /// Validates the sim-independent parts of `req` and maps them to engine options.
    /// Each sim still checks `sim`, `engine` and its own `params`.
    pub fn from_request(req: &RunRequest) -> Result<Self, String> {
        if req.schema_version != SCHEMA_VERSION {
            return Err(format!(
                "unsupported schema_version {} (expected {SCHEMA_VERSION})",
                req.schema_version
            ));
        }
        let bucket_ms = u64::from(req.options.bucket_ms);
        if bucket_ms == 0 {
            return Err("options.bucket_ms must be > 0".into());
        }
        // The run ends after the drain; no client send starts after duration_ms (the sim's concern).
        let what = if req.options.drain_ms == 0 {
            "duration_ms"
        } else {
            "(duration_ms + options.drain_ms)"
        };
        let end_ms = req
            .duration_ms
            .checked_add(req.options.drain_ms)
            .filter(|&ms| ms <= MAX_DURATION_MS)
            .ok_or_else(|| {
                format!(
                    "{what} must be <= {MAX_DURATION_MS} (its end in ns must fit a JavaScript number)"
                )
            })?;
        if end_ms.div_ceil(bucket_ms) > MAX_BUCKETS {
            return Err(format!("{what} / bucket_ms exceeds {MAX_BUCKETS} buckets"));
        }
        Ok(Self {
            end: SimTime::from_millis(end_ms),
            max_events: req.options.max_events,
            bucket_ns: bucket_ms * 1_000_000,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepOutcome {
    Running,
    Finished { truncated: bool },
}

pub struct Engine<M: Model> {
    model: M,
    ctx: Ctx<M::Event>,
    hasher: TraceHasher,
    events_processed: u64,
    opts: EngineOptions,
    seed: Seed,
    sim: String,
    engine_version: String,
    /// Set once: `(end_time_ns, truncated)`.
    finished: Option<(u64, bool)>,
    /// Buckets closed by `finish`, awaiting `take_buckets`.
    pending: Vec<BucketSnapshot>,
    pub(crate) done_emitted: bool,
}

impl<M: Model> Engine<M> {
    pub fn new(
        mut model: M,
        seed: Seed,
        sim: &str,
        engine_version: &str,
        opts: EngineOptions,
    ) -> Self {
        let mut ctx = Ctx::new(seed, opts.bucket_ns);
        model.init(&mut ctx);
        Self {
            model,
            ctx,
            hasher: TraceHasher::new(),
            events_processed: 0,
            opts,
            seed,
            sim: sim.to_owned(),
            engine_version: engine_version.to_owned(),
            finished: None,
            pending: Vec::new(),
            done_emitted: false,
        }
    }

    /// Processes up to `max_events` events; finishes the run when it is over.
    pub fn step(&mut self, max_events: u64) -> StepOutcome {
        if let Some((_, truncated)) = self.finished {
            return StepOutcome::Finished { truncated };
        }
        for _ in 0..max_events {
            let Some((&(t, _), _)) = self.ctx.queue.first_key_value() else {
                return self.finish(self.opts.end, false);
            };
            if t >= self.opts.end.as_ns() {
                return self.finish(self.opts.end, false);
            }
            if self.events_processed >= self.opts.max_events {
                // Half-open window: the last handled event (at `now`) is inside [0, now + 1).
                return self.finish(self.ctx.now.add_ns(1), true);
            }
            let (_, event) = self.ctx.queue.pop_first().expect("peeked above");
            self.ctx.now = SimTime(t);
            self.ctx.metrics.advance_to(self.ctx.now);
            self.hasher.write_u64(t);
            self.hasher.write_u64(event.trace_key());
            self.model.handle(&mut self.ctx, event);
            self.events_processed += 1;
        }
        StepOutcome::Running
    }

    fn finish(&mut self, end: SimTime, truncated: bool) -> StepOutcome {
        self.pending = self.ctx.metrics.finish(end);
        self.finished = Some((end.as_ns(), truncated));
        StepOutcome::Finished { truncated }
    }

    /// Buckets closed since the last call (including the final ones after finish).
    pub fn take_buckets(&mut self) -> Vec<BucketSnapshot> {
        let mut b = std::mem::take(&mut self.pending);
        b.extend(self.ctx.metrics.take_closed());
        b
    }

    pub fn summary(&self) -> RunSummary {
        let (end_time_ns, truncated) = self.finished.unwrap_or((self.ctx.now.as_ns(), false));
        let sim_summary = self.model.sim_summary();
        // output_hash = FNV-1a(JSON of every closed bucket, then these fields with sorted keys).
        let mut output = self.ctx.metrics.buckets_hash().clone();
        let fields = serde_json::json!({
            "engine_version": self.engine_version,
            "sim": self.sim,
            "seed": self.seed,
            "end_time_ns": end_time_ns,
            "events_processed": self.events_processed,
            "truncated": truncated,
            "sim_summary": sim_summary,
        });
        serde_json::to_writer(&mut output, &fields).expect("summary fields serialize");
        RunSummary {
            engine_version: self.engine_version.clone(),
            sim: self.sim.clone(),
            seed: self.seed,
            end_time_ns,
            events_processed: self.events_processed,
            truncated,
            result_hash: format!(
                "{:016x}",
                self.hasher.finish() ^ splitmix64(self.events_processed)
            ),
            output_hash: format!("{:016x}", output.finish()),
            sim_summary,
        }
    }

    pub fn now(&self) -> SimTime {
        self.ctx.now
    }

    pub fn events_processed(&self) -> u64 {
        self.events_processed
    }

    pub fn model(&self) -> &M {
        &self.model
    }

    /// The model's pending token frames (`Model::take_tokens`).
    pub fn take_tokens(&mut self) -> Vec<u8> {
        self.model.take_tokens()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand_xoshiro::rand_core::Rng;

    impl Traceable for u64 {
        fn trace_key(&self) -> u64 {
            *self
        }
    }

    /// Schedules `initial` in `init`, logs handled events, optionally reschedules.
    #[derive(Default)]
    struct Probe {
        initial: Vec<(u64, u64)>,
        log: Vec<u64>,
        /// Reschedule with this fixed delay on every event.
        resched: Option<u64>,
        /// Reschedule with a random 1..=1000 ns delay from stream "d".
        random: bool,
    }

    impl Model for Probe {
        type Event = u64;
        fn init(&mut self, ctx: &mut Ctx<u64>) {
            for &(t, e) in &self.initial {
                ctx.schedule_at(SimTime(t), e);
            }
        }
        fn handle(&mut self, ctx: &mut Ctx<u64>, e: u64) {
            self.log.push(e);
            if let Some(d) = self.resched {
                ctx.schedule_in(d, e + 1);
            } else if self.random {
                let d = ctx.rng("d").next_u64() % 1000 + 1;
                ctx.schedule_in(d, e + 1);
            }
        }
        fn sim_summary(&self) -> serde_json::Value {
            serde_json::json!({ "handled": self.log.len() })
        }
    }

    fn opts(end: u64, max_events: u64) -> EngineOptions {
        EngineOptions {
            end: SimTime(end),
            max_events,
            bucket_ns: 100,
        }
    }

    fn engine(p: Probe, seed: u64, o: EngineOptions) -> Engine<Probe> {
        Engine::new(p, Seed(seed), "probe", "0.0.0", o)
    }

    fn random_probe() -> Probe {
        Probe {
            initial: vec![(0, 0)],
            random: true,
            ..Probe::default()
        }
    }

    #[test]
    fn events_fire_by_time_then_insertion() {
        let p = Probe {
            initial: vec![(10, 1), (5, 2), (10, 3)],
            ..Probe::default()
        };
        let mut e = engine(p, 1, opts(100, 100));
        assert_eq!(e.step(100), StepOutcome::Finished { truncated: false });
        assert_eq!(e.model().log, [2, 1, 3]);
    }

    #[test]
    fn stops_at_end_time() {
        let p = Probe {
            initial: vec![(50, 1), (100, 2), (200, 3)],
            ..Probe::default()
        };
        let mut e = engine(p, 1, opts(100, 100));
        assert_eq!(e.step(100), StepOutcome::Finished { truncated: false });
        assert_eq!(e.model().log, [1]);
        let s = e.summary();
        assert_eq!((s.end_time_ns, s.truncated), (100, false));
    }

    #[test]
    fn step_budget_respected() {
        let p = Probe {
            initial: (1..=5).map(|i| (i, i)).collect(),
            ..Probe::default()
        };
        let mut e = engine(p, 1, opts(100, 100));
        assert_eq!(e.step(2), StepOutcome::Running);
        assert_eq!(e.events_processed(), 2);
    }

    #[test]
    fn max_events_truncates() {
        let p = Probe {
            initial: vec![(0, 0)],
            resched: Some(1),
            ..Probe::default()
        };
        let mut e = engine(p, 1, opts(u64::MAX, 1000));
        assert_eq!(e.step(u64::MAX), StepOutcome::Finished { truncated: true });
        let s = e.summary();
        assert_eq!((s.events_processed, s.truncated), (1000, true));
        // The last event ran at t=999; the run window is half-open, so it ends at 1000.
        assert_eq!(s.end_time_ns, 1000);
        let last = e.take_buckets().pop().unwrap();
        assert_eq!((last.start_ns, last.end_ns), (900, 1000));
    }

    #[test]
    fn max_events_hit_as_queue_empties_is_not_truncated() {
        let p = Probe {
            initial: vec![(1, 1), (2, 2), (500, 3)],
            ..Probe::default()
        };
        let mut e = engine(p, 1, opts(100, 2));
        e.step(u64::MAX);
        let s = e.summary();
        assert_eq!(
            (s.events_processed, s.truncated, s.end_time_ns),
            (2, false, 100)
        );
    }

    #[test]
    fn schedule_in_saturates() {
        let p = Probe {
            initial: vec![(10, 1)],
            resched: Some(u64::MAX),
            ..Probe::default()
        };
        let mut e = engine(p, 1, opts(100, 100));
        e.step(100);
        assert_eq!(e.ctx.queue.keys().next().map(|k| k.0), Some(u64::MAX));
    }

    #[test]
    fn schedule_at_clamps_to_now() {
        struct Back;
        impl Model for Back {
            type Event = u64;
            fn init(&mut self, ctx: &mut Ctx<u64>) {
                ctx.schedule_at(SimTime(50), 0);
            }
            fn handle(&mut self, ctx: &mut Ctx<u64>, e: u64) {
                if e == 0 {
                    ctx.schedule_at(SimTime(1), 1);
                }
            }
            fn sim_summary(&self) -> serde_json::Value {
                serde_json::Value::Null
            }
        }
        let mut e = Engine::new(Back, Seed(1), "b", "0", opts(100, 100));
        e.step(1);
        assert_eq!(e.ctx.queue.keys().next().map(|k| k.0), Some(50));
    }

    #[test]
    fn hash_is_deterministic_and_seed_sensitive() {
        let run = |seed| {
            let mut e = engine(random_probe(), seed, opts(100_000, u64::MAX));
            e.step(u64::MAX);
            e.summary().result_hash
        };
        assert_eq!(run(1), run(1));
        assert_ne!(run(1), run(2));
        assert_eq!(run(1).len(), 16);
    }

    /// Runs `e` through `DynRunner` in `chunk`-event steps: (all buckets, final summary).
    fn drain(
        e: &mut Engine<Probe>,
        chunk: u64,
    ) -> (Vec<BucketSnapshot>, failcraft_schema::RunSummary) {
        use crate::DynRunner;
        use failcraft_schema::RunUpdate;
        let (mut buckets, mut summary) = (Vec::new(), None);
        while !e.is_done() {
            for u in e.step_updates(chunk) {
                match u {
                    RunUpdate::Metrics { buckets: b } => buckets.extend(b),
                    RunUpdate::Done { summary: s } => summary = Some(s),
                    _ => {}
                }
            }
        }
        (buckets, summary.expect("done"))
    }

    #[test]
    fn buckets_tile_the_run_window() {
        // Property: buckets cover [0, end_time_ns) contiguously, for random normal and
        // truncated runs, bucket sizes and step sizes.
        let mut cfg = RngStreams::new(99).stream("cfg");
        let (mut normal, mut truncated) = (0, 0);
        for _ in 0..500 {
            let o = EngineOptions {
                end: SimTime(cfg.next_u64() % 20_000),
                max_events: cfg.next_u64() % 40,
                bucket_ns: cfg.next_u64() % 700 + 1,
            };
            let mut e = engine(random_probe(), cfg.next_u64(), o);
            let (buckets, s) = drain(&mut e, cfg.next_u64() % 9 + 1);
            let mut at = 0;
            for b in &buckets {
                assert_eq!(b.start_ns, at, "{o:?}: gap or overlap");
                assert!(b.end_ns > b.start_ns, "{o:?}: empty bucket");
                at = b.end_ns;
            }
            assert_eq!(at, s.end_time_ns, "{o:?}: buckets end at the run end");
            if s.truncated {
                truncated += 1;
            } else {
                normal += 1;
            }
        }
        assert!(
            normal > 50 && truncated > 50,
            "{normal} normal, {truncated} truncated"
        );
    }

    #[test]
    fn output_hash_covers_buckets_then_summary_fields() {
        use crate::fnv1a64;
        let mut e = engine(random_probe(), 3, opts(5_000, u64::MAX));
        let (buckets, s) = drain(&mut e, 7);
        let mut bytes: Vec<u8> = buckets
            .iter()
            .flat_map(|b| serde_json::to_vec(b).unwrap())
            .collect();
        let mut fields = serde_json::to_value(&s).unwrap();
        let fields = fields.as_object_mut().unwrap();
        fields.remove("result_hash");
        fields.remove("output_hash");
        bytes.extend(serde_json::to_vec(fields).unwrap());
        assert_eq!(s.output_hash, format!("{:016x}", fnv1a64(&bytes)));
        // Same request, different chunking: same output.
        let mut again = engine(random_probe(), 3, opts(5_000, u64::MAX));
        assert_eq!(drain(&mut again, 1_000).1.output_hash, s.output_hash);
    }

    #[test]
    fn stream_is_a_fresh_copy_of_the_named_stream() {
        let mut ctx = Ctx::<u64>::new(Seed(5), 100);
        let want: Vec<u64> = {
            let mut r = RngStreams::new(5).stream("k");
            (0..3).map(|_| r.next_u64()).collect()
        };
        let mut owned = ctx.stream("k");
        assert_eq!((0..3).map(|_| owned.next_u64()).collect::<Vec<_>>(), want);
        assert_eq!(ctx.rng("k").next_u64(), want[0]);
        assert_eq!(ctx.stream("k").next_u64(), want[0]);
    }

    #[test]
    fn requests_are_validated_and_mapped() {
        use failcraft_schema::{EngineKind, RunOptions};
        let req = |duration_ms, bucket_ms| RunRequest {
            schema_version: SCHEMA_VERSION,
            sim: "any".into(),
            engine: EngineKind::Exact,
            seed: Seed(1),
            duration_ms,
            params: serde_json::Value::Null,
            options: RunOptions {
                bucket_ms,
                max_events: 9,
                drain_ms: 0,
            },
        };
        assert_eq!(
            EngineOptions::from_request(&req(1500, 100)),
            Ok(EngineOptions {
                end: SimTime(1_500_000_000),
                max_events: 9,
                bucket_ns: 100_000_000
            })
        );
        let err = |r: RunRequest| EngineOptions::from_request(&r).unwrap_err();
        // Bucket cap boundary: exactly MAX_BUCKETS is fine, one more is not.
        assert!(EngineOptions::from_request(&req(1_000_000, 1)).is_ok());
        assert!(err(req(1_000_001, 1)).contains("1000000 buckets"));
        // End time must fit a JS number: MAX_DURATION_MS ms is fine, one more is not.
        assert!(EngineOptions::from_request(&req(MAX_DURATION_MS, u32::MAX)).is_ok());
        assert!(err(req(MAX_DURATION_MS + 1, u32::MAX)).contains("duration_ms must be <="));
        assert!(err(req(10, 0)).contains("bucket_ms"));
        // A drain extends the end and counts toward both limits.
        let mut d = req(1500, 100);
        d.options.drain_ms = 500;
        assert_eq!(
            EngineOptions::from_request(&d).unwrap().end,
            SimTime(2_000_000_000)
        );
        d.duration_ms = MAX_DURATION_MS;
        assert!(err(d).contains("(duration_ms + options.drain_ms) must be <="));
        let mut r = req(10, 1);
        r.schema_version = 99;
        assert!(err(r).contains("schema_version"));
    }

    #[test]
    fn dyn_runner_ends_with_done() {
        use crate::DynRunner;
        use failcraft_schema::RunUpdate;
        let mut e = engine(random_probe(), 7, opts(10_000, u64::MAX));
        let mut all = Vec::new();
        while !e.is_done() {
            all.extend(e.step_updates(10));
        }
        let Some(RunUpdate::Done { summary }) = all.last() else {
            panic!("last update is not Done: {all:?}");
        };
        assert_eq!(summary.events_processed, e.events_processed());
        assert_eq!(summary.end_time_ns, 10_000);
        assert!(e.step_updates(10).is_empty());
        // Metrics buckets cover the whole run exactly once.
        let ends: Vec<u64> = all
            .iter()
            .filter_map(|u| match u {
                RunUpdate::Metrics { buckets } => Some(buckets.iter().map(|b| b.end_ns)),
                _ => None,
            })
            .flatten()
            .collect();
        assert_eq!(ends, (1..=100).map(|i| i * 100).collect::<Vec<_>>());
    }
}
