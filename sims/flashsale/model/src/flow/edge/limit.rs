//! Shared and per-client limits for buyer and bot flow.

use std::collections::BTreeMap;
use std::ops::Range;

use failcraft_engine_core::Metrics;
use failcraft_engine_flow::dist::PROBES;
use failcraft_engine_flow::series::Carry;
use failcraft_schema::{BackendDown, RateAlgorithm, RateLimiterConfig, RateScope};

use super::{Sends, transit::Transit};
use crate::edge::limiter::{Decision, Policy, Slot};
use crate::flow::client::{BotVisit, Client, DrawVisit, MAX_TRIES};
use crate::flow::faults::Effect;
use crate::metrics::RateLimiterHandles;
use crate::model::MS;

pub(super) struct Limiter {
    cfg: RateLimiterConfig,
    policy: Policy,
    instances: f64,
    tokens: f64,
    buyer_buckets: Option<Box<BucketRanges<usize>>>,
    bot_buckets: Option<Box<BucketRanges<(usize, u32)>>>,
    window: u64,
    previous: f64,
    current: f64,
    shared_leaky: Option<SharedLeakyBuckets>,
    transit: Transit,
    allowed: Carry,
    throttled: Carry,
    delayed: Carry,
    backend_errors: Carry,
    backend_rtt_ns: u64,
    dt_ns: u64,
}

impl Limiter {
    pub(super) fn new(
        cfg: &RateLimiterConfig,
        timeout_s: Option<f64>,
        dt_ns: u64,
        track_buyer_buckets: bool,
        track_bot_buckets: bool,
    ) -> Self {
        let instances = match cfg.scope {
            RateScope::PerInstance { instances } => f64::from(instances),
            _ => 1.0,
        };
        let policy = Policy::new(cfg);
        let shared_leaky = (cfg.algorithm == RateAlgorithm::LeakyBucket
            && !matches!(cfg.scope, RateScope::PerClient {}))
        .then(|| {
            let (interval_ns, max_delay_ns) = policy.leaky_timing_ns();
            SharedLeakyBuckets {
                tails_ns: vec![0.0; instances as usize],
                cursor: 0.0,
                interval_ns: interval_ns as f64,
                max_delay_ns: max_delay_ns as f64,
            }
        });
        Self {
            cfg: cfg.clone(),
            policy,
            instances,
            tokens: f64::from(cfg.burst.max(1)) * instances,
            buyer_buckets: track_buyer_buckets.then(Box::default),
            bot_buckets: track_bot_buckets.then(Box::default),
            window: 0,
            previous: 0.0,
            current: 0.0,
            shared_leaky,
            transit: Transit::new(timeout_s),
            allowed: Carry::default(),
            throttled: Carry::default(),
            delayed: Carry::default(),
            backend_errors: Carry::default(),
            backend_rtt_ns: (failcraft_engine_flow::dist::mean_s(&cfg.backend_rtt) * 1e9).round()
                as u64,
            dt_ns,
        }
    }

    pub(super) fn retry_after_ms(&self) -> u32 {
        self.cfg.retry_after_ms.unwrap_or(0)
    }

    pub(super) fn state_bits(&self, bits: &mut Vec<u64>) {
        let global_tail = self
            .shared_leaky
            .as_ref()
            .filter(|_| matches!(self.cfg.scope, RateScope::Global {}))
            .map_or(0.0, |bucket| bucket.tails_ns[0] / self.dt_ns as f64);
        bits.extend([
            self.window,
            self.tokens.to_bits(),
            self.previous.to_bits(),
            self.current.to_bits(),
            global_tail.to_bits(),
            self.allowed.total().to_bits(),
            self.throttled.total().to_bits(),
            self.delayed.total().to_bits(),
            self.backend_errors.total().to_bits(),
        ]);
        if let Some(instances) = &self.shared_leaky
            && matches!(self.cfg.scope, RateScope::PerInstance { .. })
        {
            bits.push(instances.cursor.to_bits());
            bits.extend(instances.tails_ns.iter().map(|tail| tail.to_bits()));
        }
    }

    /// The shared counter's round trip, allowed or throttled; 0 without a reachable backend.
    pub(super) fn backend_ns(&self, backend: Option<Effect>) -> u64 {
        backend.filter(|effect| !effect.down).map_or(0, |effect| {
            self.backend_rtt_ns.saturating_add(effect.delay_ns)
        })
    }

    pub(super) fn step(
        &mut self,
        k: usize,
        sends: Sends,
        backend: Option<Effect>,
        m: &mut Metrics,
        h: RateLimiterHandles,
        client: &mut Client,
    ) -> (Sends, Sends, Sends) {
        let (next, rejected) = self.route(k, sends, backend, m, h, client);
        (next, rejected, self.transit.expired(k))
    }

    fn route(
        &mut self,
        k: usize,
        sends: Sends,
        backend: Option<Effect>,
        m: &mut Metrics,
        h: RateLimiterHandles,
        client: &mut Client,
    ) -> (Sends, Sends) {
        let mass = sends.total();
        let dt_ns = self.dt_ns;
        let backend_down = backend.is_some_and(|effect| effect.down);
        let backend_ns = self.backend_ns(backend);
        if let Some(buckets) = &mut self.shared_leaky
            && !backend_down
        {
            if mass <= 0.0 {
                return (self.transit.take(k), Sends::default());
            }
            let mut offset = 0.0;
            let parts = buckets
                .split(k as u64 * dt_ns, mass)
                .into_iter()
                .map(|(decision, part)| {
                    let start = offset / mass;
                    let share = part / mass;
                    offset += part;
                    (decision, sends.scaled_from(start, share, start, share))
                })
                .collect();
            return self.route_decisions((k, backend_ns), mass, parts, m, h, client);
        }
        if self.cfg.algorithm == RateAlgorithm::TokenBucket && k > 0 {
            let cap = f64::from(self.cfg.burst.max(1)) * self.instances;
            let refill = f64::from(self.cfg.rate_per_s) * self.instances * (dt_ns as f64 / 1e9);
            self.tokens = (self.tokens + refill).min(cap);
        }
        let (accepted, rejected, admitted) = if backend_down {
            let n = self.backend_errors.add(mass);
            if n > 0 {
                m.inc(h.backend_errors, n);
            }
            match self.cfg.on_backend_down {
                BackendDown::FailOpen => (sends, Sends::default(), mass),
                BackendDown::FailClosed => (Sends::default(), sends, 0.0),
            }
        } else if self.buyer_buckets.is_some() || self.bot_buckets.is_some() {
            if mass <= 0.0 {
                return (self.transit.take(k), Sends::default());
            }
            let parts = self.split_per_client(k as u64 * dt_ns, sends);
            return self.route_decisions((k, backend_ns), mass, parts, m, h, client);
        } else {
            let admitted = self.admit_batch(k, mass);
            let fraction = if mass > 0.0 { admitted / mass } else { 1.0 };
            (
                sends.scaled(fraction, fraction),
                sends.scaled_from(fraction, 1.0 - fraction, fraction, 1.0 - fraction),
                admitted,
            )
        };
        let n = self.allowed.add(admitted);
        if n > 0 {
            m.inc(h.allowed, n);
            m.observe_ns_n(h.delay_ns, 0, n);
        }
        let n = self.throttled.add((mass - admitted).max(0.0));
        if n > 0 {
            m.inc(h.throttled, n);
        }
        if admitted > 0.0 {
            self.transit
                .pass_after(k, dt_ns, backend_ns, accepted, client);
        }
        (self.transit.take(k), rejected)
    }

    fn route_decisions(
        &mut self,
        (k, backend_ns): (usize, u64),
        incoming: f64,
        mut parts: BTreeMap<Decision, Sends>,
        m: &mut Metrics,
        h: RateLimiterHandles,
        client: &mut Client,
    ) -> (Sends, Sends) {
        let rejected = parts.remove(&Decision::Reject).unwrap_or_default();
        let mut admitted = 0.0;
        for (decision, part) in parts {
            let (queue_ns, counter, handle) = match decision {
                Decision::Allow => (0, &mut self.allowed, h.allowed),
                Decision::Delay(ns) => (ns, &mut self.delayed, h.delayed),
                Decision::Reject => unreachable!("removed rejected visits"),
            };
            let mass = part.total();
            admitted += mass;
            let n = counter.add(mass);
            if n > 0 {
                m.inc(handle, n);
                m.observe_ns_n(h.delay_ns, queue_ns, n);
            }
            if mass > 0.0 {
                self.transit.pass_after(
                    k,
                    self.dt_ns,
                    backend_ns.saturating_add(queue_ns),
                    part,
                    client,
                );
            }
        }
        let n = self.throttled.add((incoming - admitted).max(0.0));
        if n > 0 {
            m.inc(h.throttled, n);
        }
        (self.transit.take(k), rejected)
    }

    fn admit_batch(&mut self, k: usize, mass: f64) -> f64 {
        if matches!(self.cfg.scope, RateScope::PerClient {}) {
            // The untracked identities have enough burst capacity for all their visits.
            mass
        } else if self.cfg.algorithm == RateAlgorithm::TokenBucket {
            let allowed = mass.min(self.tokens);
            self.tokens -= allowed;
            allowed
        } else {
            let width = u64::from(self.cfg.window_ms) * MS;
            let now = k as u64 * self.dt_ns;
            let window = now / width;
            if window != self.window {
                self.previous = if window == self.window + 1 {
                    self.current
                } else {
                    0.0
                };
                self.current = 0.0;
                self.window = window;
            }
            let limit = (u64::from(self.cfg.rate_per_s) * u64::from(self.cfg.window_ms) / 1000)
                as f64
                * self.instances;
            let tail = if self.cfg.algorithm == RateAlgorithm::SlidingWindow {
                let remain = 1.0 - (now % width) as f64 / width as f64;
                (self.previous / self.instances * remain).floor() * self.instances
            } else {
                0.0
            };
            let allowed = mass.min((limit - tail - self.current).max(0.0));
            self.current += allowed;
            allowed
        }
    }

    fn split_per_client(&mut self, now_ns: u64, mut sends: Sends) -> BTreeMap<Decision, Sends> {
        let bots = sends.take_bots();
        let mut routed = BTreeMap::<Decision, Sends>::new();
        if let Some(buckets) = &mut self.buyer_buckets {
            let visits = std::mem::take(&mut sends.draw_visits);
            debug_assert!(
                (visits.iter().map(|v| v.mass()).sum::<f64>() - sends.total()).abs()
                    <= 1e-9 * sends.total().max(1.0),
                "buyer bucket routes must preserve all identities"
            );
            let mut parts = BTreeMap::<Decision, Vec<DrawVisit>>::new();
            for visit in visits {
                buckets.charge(
                    visit.origin,
                    visit.from..visit.to,
                    now_ns,
                    &self.policy,
                    |from, to, decision| {
                        parts
                            .entry(decision)
                            .or_default()
                            .push(DrawVisit { from, to, ..visit });
                    },
                );
            }
            routed.extend(
                parts
                    .into_iter()
                    .map(|(decision, visits)| (decision, buyer_sends(&sends, visits))),
            );
        } else {
            routed.insert(Decision::Allow, sends);
        }
        if let Some(buckets) = &mut self.bot_buckets {
            for visit in bots.bot_visits {
                buckets.charge(
                    (visit.origin, visit.account),
                    visit.from..visit.to,
                    now_ns,
                    &self.policy,
                    |from, to, decision| {
                        let sends = routed.entry(decision).or_default();
                        sends.bot_edge_s = bots.bot_edge_s;
                        sends.add_bot(BotVisit { from, to, ..visit });
                    },
                );
            }
        } else {
            routed.entry(Decision::Allow).or_default().merge(bots);
        }
        routed
    }
}

struct SharedLeakyBuckets {
    tails_ns: Vec<f64>,
    /// Next instance in request order, including any fractional visit.
    cursor: f64,
    interval_ns: f64,
    max_delay_ns: f64,
}

impl SharedLeakyBuckets {
    fn split(&mut self, now_ns: u64, mass: f64) -> BTreeMap<Decision, f64> {
        let mut decisions = BTreeMap::new();
        let now = now_ns as f64;
        let count = self.tails_ns.len() as f64;
        let rounds = (mass / count).floor();
        let end = self.cursor + mass % count;
        let overlap = |start: f64| (end.min(start + 1.0) - self.cursor.max(start)).max(0.0);
        for (ix, tail) in self.tails_ns.iter_mut().enumerate() {
            // Complete rounds spend equally across instances. Only the last
            // partial round needs to follow the cursor through the wrap.
            let incoming = rounds + overlap(ix as f64) + overlap(ix as f64 + count);
            if incoming <= 0.0 {
                continue;
            }
            let start = tail.max(now);
            let wait = start - now;
            let slots = ((self.max_delay_ns - wait) / self.interval_ns).floor() + 1.0;
            let admitted = incoming.min(slots.max(0.0));
            let immediate = if wait == 0.0 { admitted.min(1.0) } else { 0.0 };
            if immediate > 0.0 {
                *decisions.entry(Decision::Allow).or_default() += immediate;
            }
            if admitted < incoming {
                *decisions.entry(Decision::Reject).or_default() += incoming - admitted;
            }

            let delayed = admitted - immediate;
            let probes = delayed.ceil().min(PROBES as f64) as usize;
            let mut offset = 0.0;
            for probe in 1..=probes {
                let end = if probe == probes {
                    delayed
                } else {
                    (delayed * probe as f64 / probes as f64).ceil()
                };
                let midpoint = ((offset + end) * 0.5).floor();
                let delay = wait + (immediate + midpoint) * self.interval_ns;
                *decisions
                    .entry(Decision::Delay((delay.round() as u64).max(1)))
                    .or_default() += end - offset;
                offset = end;
            }
            if admitted > 0.0 {
                *tail = start + admitted * self.interval_ns;
            }
        }
        // Throttles still consume their turn in the exact router.
        self.cursor = end % count;
        decisions
    }
}

#[derive(Default)]
struct BucketRanges<K> {
    /// Account ranges have a common balance until later visits split them.
    accounts: BTreeMap<K, Vec<BucketSpan>>,
    replacement: Vec<BucketSpan>,
}

#[derive(Clone, Copy)]
struct BucketSpan {
    from: f64,
    to: f64,
    slot: Slot,
}

impl<K: Ord> BucketRanges<K> {
    fn charge(
        &mut self,
        account: K,
        visit: Range<f64>,
        now_ns: u64,
        policy: &Policy,
        mut deliver: impl FnMut(f64, f64, Decision),
    ) {
        let full = policy.new_slot();
        let replacement = &mut self.replacement;
        let spans = self.accounts.entry(account).or_default();
        let start = spans.partition_point(|span| span.to <= visit.start);
        let end = start + spans[start..].partition_point(|span| span.from < visit.end);
        let overlaps = &spans[start..end];
        if let Some(first) = overlaps.first().filter(|span| span.from < visit.start) {
            replacement.push(BucketSpan {
                to: visit.start,
                ..*first
            });
        }
        {
            let mut charge = |from, to, mut slot: Slot| {
                deliver(from, to, policy.decide(now_ns, &mut slot));
                if let Some(last) = replacement
                    .last_mut()
                    .filter(|last| last.to == from && last.slot == slot)
                {
                    last.to = to;
                } else {
                    replacement.push(BucketSpan { from, to, slot });
                }
            };
            let mut from = visit.start;
            for span in overlaps {
                if from < span.from {
                    charge(from, span.from, full);
                    from = span.from;
                }
                let to = span.to.min(visit.end);
                charge(from, to, span.slot);
                from = to;
            }
            if from < visit.end {
                charge(from, visit.end, full);
            }
        }
        if let Some(last) = overlaps.last().filter(|span| span.to > visit.end) {
            replacement.push(BucketSpan {
                from: visit.end,
                ..*last
            });
        }
        spans.splice(start..end, replacement.drain(..));
    }
}

pub(super) fn buyer_sends(source: &Sends, draw_visits: Vec<DrawVisit>) -> Sends {
    let mut sends = Sends {
        draw_visits,
        age_s: source.age_s,
        edge_s: source.edge_s,
        held_s: source.held_s,
        refresh_used: source.refresh_used,
        edge_refresh_due: source.edge_refresh_due,
        refresh_suppressed: source.refresh_suppressed,
        suppressed_refresh_used: source.suppressed_refresh_used,
        ..Sends::default()
    };
    let mut tarpitted = [0.0; MAX_TRIES + 1];
    let mut issued_tarpitted = [0.0; MAX_TRIES + 1];
    for visit in &sends.draw_visits {
        let mass = visit.mass();
        let issued = visit.issued_share.is_some();
        sends.early += mass * visit.early;
        if visit.timed_out {
            let class = if visit.try_ix == MAX_TRIES {
                2
            } else {
                usize::from(visit.replay)
            };
            sends.orphaned[class] += mass;
            sends.orphan_lottery[class] += mass * f64::from(issued);
            sends.orphan_tarpit[class] += mass * f64::from(visit.tarpitted);
            if visit.room_until_s > 0.0 {
                sends.orphan_rooms[class] += mass;
                sends.orphan_expiry[class] += mass * visit.room_until_s;
            }
        } else {
            if visit.try_ix == MAX_TRIES {
                sends.double_click += mass;
            } else if visit.replay {
                sends.replay[visit.try_ix] += mass;
            } else {
                sends.full[visit.try_ix] += mass;
            }
            sends.lottery_share[visit.try_ix] += mass * f64::from(issued);
            if visit.room_until_s > 0.0 {
                sends.room_share[visit.try_ix] += mass;
                sends.room_until_s[visit.try_ix] += mass * visit.room_until_s;
            }
            tarpitted[visit.try_ix] += mass * f64::from(visit.tarpitted);
            issued_tarpitted[visit.try_ix] += mass * f64::from(issued && visit.tarpitted);
        }
    }
    for (try_ix, mass) in sends
        .full
        .into_iter()
        .zip(sends.replay)
        .map(|(full, replay)| full + replay)
        .chain([sends.double_click])
        .enumerate()
    {
        if mass > 0.0 {
            if sends.room_share[try_ix] > 0.0 {
                sends.room_until_s[try_ix] /= sends.room_share[try_ix];
                sends.room_share[try_ix] /= mass;
            }
            let issued = sends.lottery_share[try_ix];
            sends.lottery_share[try_ix] /= mass;
            sends.tarpit_share[try_ix] = if issued > 0.0 {
                issued_tarpitted[try_ix] / issued
            } else {
                tarpitted[try_ix] / mass
            };
        }
    }
    let total = sends.total();
    if total > 0.0 {
        sends.early /= total;
        let source_total = source.total();
        if source_total > 0.0 {
            sends.challenge = source.challenge.map(|mass| mass * (total / source_total));
        }
    }
    sends
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instance_leaky_buckets_advance_past_throttled_requests() {
        let mut buckets = SharedLeakyBuckets {
            tails_ns: vec![0.0; 2],
            cursor: 0.0,
            interval_ns: 100.0,
            max_delay_ns: 0.0,
        };
        for (at, decision) in [
            (10, Decision::Allow),
            (20, Decision::Allow),
            (30, Decision::Reject),
            (110, Decision::Reject),
            (111, Decision::Allow),
        ] {
            assert_eq!(buckets.split(at, 1.0), BTreeMap::from([(decision, 1.0)]));
        }
    }

    #[test]
    fn instance_leaky_buckets_keep_fractional_round_robin_position() {
        let mut buckets = SharedLeakyBuckets {
            tails_ns: vec![0.0; 2],
            cursor: 0.0,
            interval_ns: 100.0,
            max_delay_ns: 200.0,
        };
        assert_eq!(
            buckets.split(0, 4.5),
            BTreeMap::from([
                (Decision::Allow, 2.0),
                (Decision::Delay(100), 2.0),
                (Decision::Delay(200), 0.5),
            ])
        );
        assert_eq!(
            buckets.split(250, 1.5),
            BTreeMap::from([(Decision::Allow, 1.5)])
        );
        assert_eq!(buckets.tails_ns, [300.0, 350.0]);
        assert_eq!(buckets.cursor, 0.0);
    }
}
