//! The buyers box as flows (F5): first sends from the arrival law, double clicks, retries
//! after errors and client timeouts, and the early/late fairness class. Every mass carries
//! its early share.

use failcraft_engine_core::Metrics;
use failcraft_engine_flow::dist::{PROBES, probe_u, quantile_s};
use failcraft_engine_flow::series::{Carry, DelayLine};
use failcraft_schema::{Arrival, Backoff, Scenario};
use hdrhistogram::Histogram;

use crate::entities::Outcome;
use crate::metrics::{Handles, TIMEOUT, outcome_ix};

/// Tries per buyer (the P2a-29 cap, `MAX_CLIENT_ATTEMPTS`).
pub(crate) const MAX_TRIES: usize = 10;

/// Probe stages (F3): think time is stage 0 by F5.
const THINK: usize = 0;
const DOUBLE_CLICK: usize = 1;
const BACKOFF: usize = 2;

/// What the buyers send in one tick. `full[0]` is the first sends; `full[a]` / `replay[a]` are
/// try `a`. `early` is the mass-weighted early share of all of it, in [0, 1].
#[derive(Clone, Copy, Debug)]
pub(crate) struct Sends {
    pub full: [f64; MAX_TRIES],
    pub replay: [f64; MAX_TRIES],
    pub double_click: f64,
    pub early: f64,
}

/// `(ticks ahead, weight)` per distinct probe delay: `max(1, ⌈d/dt⌉)`, weight = probes / J.
pub(super) type Delays = Vec<(usize, f64)>;

pub(super) fn delays(delays_s: [f64; PROBES], dt_s: f64) -> Delays {
    let mut ticks = delays_s.map(|d| ((d / dt_s).ceil() as usize).max(1));
    ticks.sort_unstable();
    let mut out: Delays = Vec::new();
    for t in ticks {
        match out.last_mut() {
            Some((at, w)) if *at == t => *w += 1.0 / PROBES as f64,
            _ => out.push((t, 1.0 / PROBES as f64)),
        }
    }
    out
}

/// The backoff bound before retry number `r` (1-based), as in the exact `backoff_ns`.
pub(super) fn backoff_bound_s(b: &Backoff, r: usize) -> f64 {
    let bound_ms = |base: u32, cap: u32| {
        let factor = 1u64.checked_shl(r as u32 - 1).unwrap_or(u64::MAX);
        u64::from(base).saturating_mul(factor).min(u64::from(cap))
    };
    let ms = match *b {
        Backoff::None {} => 0,
        Backoff::Fixed { ms } => u64::from(ms),
        Backoff::Exponential { base_ms, cap_ms }
        | Backoff::FullJitter { base_ms, cap_ms }
        | Backoff::DecorrelatedJitter { base_ms, cap_ms } => bound_ms(base_ms, cap_ms),
    };
    ms as f64 / 1e3
}

/// The probe delays before retry number `r`: full jitter spreads uniformly on [0, bound].
pub(super) fn backoff_s(b: &Backoff, r: usize) -> [f64; PROBES] {
    let bound = backoff_bound_s(b, r);
    match b {
        Backoff::FullJitter { .. } | Backoff::DecorrelatedJitter { .. } => {
            std::array::from_fn(|j| bound * probe_u(BACKOFF, j))
        }
        Backoff::None {} | Backoff::Fixed { .. } | Backoff::Exponential { .. } => [bound; PROBES],
    }
}

pub(super) fn double_click_s(s: &Scenario) -> [f64; PROBES] {
    std::array::from_fn(|j| quantile_s(&s.buyers.double_click_delay, probe_u(DOUBLE_CLICK, j)))
}

/// Ticks the client's delay lines reach ahead: `timeout_ms + max backoff bound + max
/// double-click probe delay + 1 s`.
pub(crate) fn horizon_ticks(s: &Scenario, dt_s: f64) -> usize {
    let b = &s.buyers;
    let backoff = (1..b.retry.max_attempts as usize)
        .map(|r| backoff_bound_s(&b.retry.backoff, r))
        .fold(0.0, f64::max);
    let dc = double_click_s(s).into_iter().fold(0.0, f64::max);
    let secs = f64::from(b.timeout_ms) / 1e3 + backoff + dc + 1.0;
    (secs / dt_s).ceil() as usize
}

/// The arrival CDF `F(t)` (D1 laws), `t` in seconds from the start.
struct ArrivalLaw {
    arrival: Arrival,
    n: u64,
}

impl ArrivalLaw {
    fn spike(t: f64, w: f64) -> f64 {
        if t <= 0.0 {
            0.0
        } else if t >= w {
            1.0
        } else {
            let x = 1.0 - t / w;
            1.0 - x * x
        }
    }

    fn cdf(&self, t: f64) -> f64 {
        let secs = |ms: u32| f64::from(ms) / 1e3;
        match self.arrival {
            Arrival::Spike { window_ms } => Self::spike(t, secs(window_ms)),
            Arrival::Uniform { window_ms } => (t / secs(window_ms)).clamp(0.0, 1.0),
            Arrival::Waves {
                count,
                window_ms,
                gap_ms,
            } => {
                if t <= 0.0 {
                    return 0.0;
                }
                // wave k holds the buyers i with i mod count = k
                let (c, n) = (u64::from(count), self.n);
                let (q, r) = (n / c, n % c);
                let prefix = |k: u64| (k * q + k.min(r)) as f64 / n as f64;
                let (w, period) = (secs(window_ms), secs(window_ms) + secs(gap_ms));
                let k = (t / period).floor();
                if k >= c as f64 {
                    return 1.0;
                }
                let k = k as u64;
                let tau = t - k as f64 * period;
                if tau < w {
                    let share = (q + u64::from(k < r)) as f64 / n as f64;
                    prefix(k) + share * Self::spike(tau, w)
                } else {
                    prefix(k + 1)
                }
            }
        }
    }
}

pub(crate) struct Client {
    n: f64,
    law: ArrivalLaw,
    think_s: [f64; PROBES],
    dt_s: f64,
    total_ticks: usize,
    max_attempts: usize,
    timeout_ms: u32,
    dc_prob: f64,
    dc_delays: Delays,
    /// Index `r − 1`: the delays before retry number `r`.
    backoff: Vec<Delays>,
    /// Early cut `t_cut` (infinite when the stock outlasts every send) and `G(t_cut)`.
    t_cut: f64,
    g_cut: f64,
    /// First-send mass so far and `G` at the start of the next tick.
    sent: f64,
    g_prev: f64,
    /// Index `r − 1`: `[full, full early, replay, replay early]` mass of retry `r`.
    retry_lines: Vec<DelayLine<4>>,
    /// `[mass, early mass]` of double clicks.
    dc_line: DelayLine<2>,
    outcomes: [Carry; 6],
    retries: Carry,
    latency: Carry,
    /// Every recorded attempt latency, for the run summary (as the exact engine's).
    hist: Histogram<u64>,
    ok: f64,
    ok_early: f64,
    /// This tick's first-try outcome mass, and the last tick's shares that had any.
    mix_acc: [f64; 5],
    mix: [f64; 5],
}

impl Client {
    /// `horizon_ticks` must be at least [`horizon_ticks`]`(s, dt_s)`; mass due at or after
    /// `total_ticks` is dropped (it is never sent).
    pub(crate) fn new(s: &Scenario, dt_s: f64, horizon_ticks: usize, total_ticks: usize) -> Client {
        let b = &s.buyers;
        let law = ArrivalLaw {
            arrival: b.arrival.clone(),
            n: u64::from(b.count),
        };
        let think_s = std::array::from_fn(|j| quantile_s(&b.think_time, probe_u(THINK, j)));
        let max_attempts = (b.retry.max_attempts as usize).min(MAX_TRIES);
        let horizon = horizon_ticks.min(total_ticks);
        // a client never waits longer than its timeout, as in the exact engine
        let timeout_ns = u64::from(b.timeout_ms) * 1_000_000;
        let hist = Histogram::new_with_bounds(1, timeout_ns.max(2), 3).expect("bounds are valid");
        let mut c = Client {
            n: f64::from(b.count),
            law,
            think_s,
            dt_s,
            total_ticks,
            max_attempts,
            timeout_ms: b.timeout_ms,
            dc_prob: b.double_click_prob,
            dc_delays: delays(double_click_s(s), dt_s),
            backoff: (1..max_attempts)
                .map(|r| delays(backoff_s(&b.retry.backoff, r), dt_s))
                .collect(),
            t_cut: f64::INFINITY,
            g_cut: 1.0,
            sent: 0.0,
            g_prev: 0.0,
            retry_lines: (1..max_attempts).map(|_| DelayLine::new(horizon)).collect(),
            dc_line: DelayLine::new(horizon),
            outcomes: Default::default(),
            retries: Carry::default(),
            latency: Carry::default(),
            hist,
            ok: 0.0,
            ok_early: 0.0,
            mix_acc: [0.0; 5],
            mix: [0.0, 1.0, 0.0, 0.0, 0.0],
        };
        // N·G(t_cut) = stock₀ by 64 bisection steps on [0, run end]
        let stock = s.skus[0].stock as f64;
        let end = total_ticks as f64 * dt_s;
        if c.n * c.g(end) > stock {
            let (mut lo, mut hi) = (0.0, end);
            for _ in 0..64 {
                let mid = (lo + hi) / 2.0;
                if c.n * c.g(mid) <= stock {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            c.t_cut = lo;
            c.g_cut = c.g(lo);
        }
        c
    }

    /// `G(t) = (1/J) Σ_j F(t − think_j)`: the share of buyers whose first send is before `t`.
    fn g(&self, t: f64) -> f64 {
        let sum: f64 = self.think_s.iter().map(|d| self.law.cdf(t - d)).sum();
        sum / PROBES as f64
    }

    /// What the buyers send in tick `k`. Call once per tick, in order, before any `respond`
    /// or `timeout` of that tick.
    pub(crate) fn sends(&mut self, k: usize) -> Sends {
        let (t0, t1) = (k as f64 * self.dt_s, (k + 1) as f64 * self.dt_s);
        let g1 = self.g(t1);
        // against the running total, so rounding never drifts the cumulative mass
        let first = (self.n * g1 - self.sent).max(0.0);
        self.sent += first;
        let share = if t1 <= self.t_cut {
            1.0
        } else if t0 >= self.t_cut || g1 <= self.g_prev {
            0.0
        } else {
            ((self.g_cut - self.g_prev) / (g1 - self.g_prev)).clamp(0.0, 1.0)
        };
        self.g_prev = g1;
        let first_early = first * share;
        if self.dc_prob > 0.0 && first > 0.0 {
            let (m, e) = (self.dc_prob * first, self.dc_prob * first_early);
            for &(t, w) in &self.dc_delays {
                let at = k.saturating_add(t);
                if at < self.total_ticks {
                    self.dc_line.add(k, at, [m * w, e * w]);
                }
            }
        }
        let mut out = Sends {
            full: [0.0; MAX_TRIES],
            replay: [0.0; MAX_TRIES],
            double_click: 0.0,
            early: 0.0,
        };
        out.full[0] = first;
        let (mut mass, mut early) = (first, first_early);
        for (i, line) in self.retry_lines.iter_mut().enumerate() {
            let [f, fe, r, re] = line.take(k);
            (out.full[i + 1], out.replay[i + 1]) = (f, r);
            mass += f + r;
            early += fe + re;
        }
        let [d, de] = self.dc_line.take(k);
        out.double_click = d;
        mass += d;
        early += de;
        out.early = if mass > 0.0 {
            (early / mass).clamp(0.0, 1.0)
        } else {
            0.0
        };
        if self.mix_acc.iter().sum::<f64>() > 0.0 {
            self.mix = shares(&self.mix_acc);
            self.mix_acc = [0.0; 5];
        }
        out
    }

    /// Try `try_ix` of `mass` (early share `early`) got `o` after `latency_s`. An `Error`
    /// schedules full try `try_ix + 1` after the buyer backoff while `try_ix + 1 <
    /// max_attempts`; a response that must never retry (a double click) passes `MAX_TRIES`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn respond(
        &mut self,
        k: usize,
        try_ix: usize,
        mass: f64,
        early: f64,
        o: Outcome,
        latency_s: f64,
        m: &mut Metrics,
        h: &Handles,
    ) {
        let ix = outcome_ix(o);
        self.record(ix, mass, (latency_s * 1e9).round() as u64, m, h);
        match o {
            Outcome::Ok => {
                self.ok += mass;
                self.ok_early += mass * early;
            }
            Outcome::Error => self.retry(k, try_ix, mass, early, false, m, h),
            // the flow never answers pending: it models no D15 flows
            Outcome::SoldOut
            | Outcome::PaymentFailed
            | Outcome::LimitExceeded
            | Outcome::Pending
            | Outcome::Throttled { .. }
            | Outcome::Blocked
            | Outcome::NotSelected
            | Outcome::NotStarted
            | Outcome::Entered => {}
        }
        if try_ix == 0 && o != Outcome::Error {
            self.mix_acc[ix] += mass;
        }
    }

    /// Try `try_ix` of `mass` hit the client timeout in tick `k`: latency `timeout_ms`
    /// (censored), then the next try as a replay (`replay`) or a full try.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn timeout(
        &mut self,
        k: usize,
        try_ix: usize,
        mass: f64,
        early: f64,
        replay: bool,
        m: &mut Metrics,
        h: &Handles,
    ) {
        self.record(TIMEOUT, mass, u64::from(self.timeout_ms) * 1_000_000, m, h);
        self.retry(k, try_ix, mass, early, replay, m, h);
    }

    #[cfg(test)]
    pub(crate) fn timeout_ticks(&self) -> u32 {
        ((f64::from(self.timeout_ms) / 1e3 / self.dt_s).ceil() as u32).max(1)
    }

    /// Total and early `ok` mass.
    pub(crate) fn winners(&self) -> (f64, f64) {
        (self.ok, self.ok_early)
    }

    /// Outcome shares of the first tries completed this tick, errors excluded (the last
    /// tick's that had any; all `sold_out` before the first).
    pub(crate) fn replay_mix(&self) -> [f64; 5] {
        if self.mix_acc.iter().sum::<f64>() > 0.0 {
            shares(&self.mix_acc)
        } else {
            self.mix
        }
    }

    fn record(&mut self, ix: usize, mass: f64, latency_ns: u64, m: &mut Metrics, h: &Handles) {
        let n = self.outcomes[ix].add(mass);
        if n > 0 {
            m.inc(h.buyers[ix], n);
        }
        let n = self.latency.add(mass);
        m.observe_ns_n(h.buyer_latency, latency_ns, n);
        if n > 0 {
            self.hist.saturating_record_n(latency_ns, n);
        }
    }

    /// Every recorded attempt latency.
    pub(crate) fn latency(&self) -> &Histogram<u64> {
        &self.hist
    }

    #[allow(clippy::too_many_arguments)]
    fn retry(
        &mut self,
        k: usize,
        try_ix: usize,
        mass: f64,
        early: f64,
        replay: bool,
        m: &mut Metrics,
        h: &Handles,
    ) {
        let r = try_ix + 1;
        if r >= self.max_attempts {
            return;
        }
        let n = self.retries.add(mass);
        if n > 0 {
            m.inc(h.buyer_retries, n);
        }
        let e = mass * early;
        // ponytail: full jitter costs one add per distinct probe delay per call; batch per
        // tick if the server calls this per probe and profiling shows it.
        for &(t, w) in &self.backoff[r - 1] {
            let at = k.saturating_add(t);
            if at < self.total_ticks {
                let add = if replay {
                    [0.0, 0.0, mass * w, e * w]
                } else {
                    [mass * w, e * w, 0.0, 0.0]
                };
                self.retry_lines[r - 1].add(k, at, add);
            }
        }
    }
}

fn shares(acc: &[f64; 5]) -> [f64; 5] {
    let sum: f64 = acc.iter().sum();
    acc.map(|x| x / sum)
}

#[cfg(test)]
mod tests {
    use super::*;
    use failcraft_engine_core::{Metrics, SimTime};
    use failcraft_schema::BucketSnapshot;
    use serde_json::{Value, json};

    const DT: f64 = 0.001;

    /// `tests/common::scenario`'s shape: uniform 1,000 ms, no double clicks, think 0,
    /// one try, timeout 10 s; `patch` edits the JSON first.
    fn scen(count: u32, stock: u64, patch: impl FnOnce(&mut Value)) -> Scenario {
        let mut v = json!({
            "skus": [{"id": "sku-0", "stock": stock}],
            "buyers": {
                "count": count,
                "arrival": {"kind": "uniform", "window_ms": 1000},
                "double_click_prob": 0.0,
                "double_click_delay": {"kind": "constant", "ns": 0},
                "think_time": {"kind": "constant", "ns": 0},
                "retry": {"max_attempts": 1, "backoff": {"kind": "none"}},
                "timeout_ms": 10000
            },
            "payment_window_ms": 900000
        });
        patch(&mut v["buyers"]);
        serde_json::from_value(v).unwrap()
    }

    fn client(s: &Scenario, total_ticks: usize) -> Client {
        Client::new(s, DT, horizon_ticks(s, DT), total_ticks)
    }

    /// Buyer handles only: outcome `i` is counter `o{i}`.
    fn handles(m: &mut Metrics) -> Handles {
        Handles {
            buyers: std::array::from_fn(|i| m.counter(&format!("o{i}"))),
            bots: None,
            buyer_retries: m.counter("retries"),
            buyer_abandoned: m.counter("abandoned"),
            buyer_refreshes: m.counter("refreshes"),
            buyer_latency: m.histogram("latency"),
            edges: Vec::new(),
            lb_forwarded: Vec::new(),
            checkouts: Vec::new(),
            stores: Vec::new(),
            payments: Vec::new(),
            webhooks: Vec::new(),
            poolers: Vec::new(),
            queues: Vec::new(),
            workers: Vec::new(),
            relays: Vec::new(),
            expiry: None,
            reconcilers: Vec::new(),
            k8s: None,
            faults: Vec::new(),
            skus: Vec::new(),
        }
    }

    fn one_bucket(m: &mut Metrics) -> BucketSnapshot {
        let mut b = m.finish(SimTime(1_000_000_000));
        assert_eq!(b.len(), 1);
        b.pop().unwrap()
    }

    fn rel(a: f64, b: f64) -> f64 {
        (a - b).abs() / b
    }

    #[test]
    fn spike_sends_follow_the_arrival_law() {
        let s = scen(1_000_000, 0, |b| {
            b["arrival"] = json!({"kind": "spike", "window_ms": 2000})
        });
        let mut c = client(&s, 2000);
        let v: Vec<f64> = (0..2000).map(|k| c.sends(k).full[0]).collect();
        assert!(rel(v.iter().sum(), 1e6) <= 1e-6);
        assert!(rel(v[..1000].iter().sum(), 750_000.0) <= 1e-9);
    }

    #[test]
    fn waves_split_buyers_by_index() {
        let s =
            scen(
                10,
                0,
                |b| {
                    b["arrival"] =
                        json!({"kind": "waves", "count": 3, "window_ms": 100, "gap_ms": 100})
                },
            );
        let mut c = client(&s, 1000);
        let v: Vec<f64> = (0..1000).map(|k| c.sends(k).full[0]).collect();
        // wave k starts at k·200 ms: indices {0,3,6,9}, {1,4,7}, {2,5,8}
        for (w, want) in [4.0, 3.0, 3.0].into_iter().enumerate() {
            let got: f64 = v[w * 200..w * 200 + 100].iter().sum();
            assert!((got - want).abs() <= 1e-9 * want, "wave {w}: {got}");
        }
    }

    #[test]
    fn constant_think_time_shifts_sends() {
        let s = scen(1000, 0, |b| {
            b["think_time"] = json!({"kind": "constant", "ns": 500_000_000})
        });
        let mut c = client(&s, 2000);
        let v: Vec<f64> = (0..2000).map(|k| c.sends(k).full[0]).collect();
        assert!(v[..500].iter().all(|&x| x == 0.0));
        assert!(v[500] > 0.0);
        assert_eq!(v.iter().sum::<f64>(), 1000.0);
    }

    #[test]
    fn double_clicks_follow_their_delay() {
        let s = scen(1000, 0, |b| {
            b["double_click_prob"] = json!(0.5);
            b["double_click_delay"] = json!({"kind": "constant", "ns": 100_000_000});
        });
        let mut c = client(&s, 2000);
        let v: Vec<Sends> = (0..2000).map(|k| c.sends(k)).collect();
        assert!(v[..100].iter().all(|x| x.double_click == 0.0));
        for k in 0..1900 {
            let (dc, first) = (v[k + 100].double_click, v[k].full[0]);
            assert!(
                (dc - 0.5 * first).abs() <= 1e-12,
                "tick {k}: {dc} vs {first}"
            );
        }
    }

    #[test]
    fn errors_retry_until_max_attempts() {
        let s =
            scen(
                1,
                0,
                |b| {
                    b["retry"] = json!({"max_attempts": 3, "backoff": {"kind": "fixed", "ms": 100}})
                },
            );
        let mut m = Metrics::new(1_000_000_000);
        let h = handles(&mut m);
        let mut c = client(&s, 1000);
        let mut retries = Vec::new();
        for k in 0..1000 {
            let x = c.sends(k);
            retries.push(x.full);
            if let Some(t) = [0, 100, 200].iter().position(|&at| at == k) {
                let mass = if t == 0 { 1.0 } else { x.full[t] };
                c.respond(k, t, mass, 1.0, Outcome::Error, 0.002, &mut m, &h);
            }
        }
        for (k, full) in retries.iter().enumerate() {
            let want_1 = if k == 100 { 1.0 } else { 0.0 };
            let want_2 = if k == 200 { 1.0 } else { 0.0 };
            assert_eq!((full[1], full[2]), (want_1, want_2), "tick {k}");
            assert!(full[3..].iter().all(|&x| x == 0.0), "tick {k}");
        }
        let b = one_bucket(&mut m);
        assert_eq!(b.counters["retries"], 2);
        assert_eq!(b.counters["o4"], 3);
    }

    #[test]
    fn timeout_retry_is_a_replay_when_asked() {
        let s =
            scen(
                1,
                0,
                |b| b["retry"] = json!({"max_attempts": 2, "backoff": {"kind": "fixed", "ms": 10}}),
            );
        let mut m = Metrics::new(1_000_000_000);
        let h = handles(&mut m);
        let mut c = client(&s, 100);
        c.sends(0);
        c.timeout(0, 0, 1.0, 0.0, true, &mut m, &h);
        c.timeout(0, 0, 2.0, 0.0, false, &mut m, &h);
        for k in 1..10 {
            c.sends(k);
        }
        let x = c.sends(10);
        assert_eq!((x.replay[1], x.full[1]), (1.0, 2.0));
        assert_eq!(x.early, 0.0);
        assert_eq!(c.timeout_ticks(), 10_000);
        let b = one_bucket(&mut m);
        assert_eq!((b.counters["o5"], b.counters["retries"]), (3, 3));
        let lat = &b.histograms["latency"];
        assert_eq!(lat.count, 3);
        assert!(rel(lat.p50_ns as f64, 1e10) <= 1e-3);
    }

    #[test]
    fn early_cut_matches_stock() {
        let s = scen(1000, 250, |_| {});
        let mut c = client(&s, 2000);
        let early: Vec<f64> = (0..2000).map(|k| c.sends(k).early).collect();
        assert!(early[..250].iter().all(|&e| e == 1.0));
        // t_cut = 250 ms falls on tick 250's start
        assert!(early[250] < 1e-9, "{}", early[250]);
        assert!(early[251..].iter().all(|&e| e == 0.0));
    }

    #[test]
    fn replay_mix_counts_first_tries_and_winners_split_early() {
        let s = scen(1, 0, |b| {
            b["retry"] = json!({"max_attempts": 2, "backoff": {"kind": "none"}})
        });
        let mut m = Metrics::new(1_000_000_000);
        let h = handles(&mut m);
        let mut c = client(&s, 100);
        assert_eq!(c.replay_mix(), [0.0, 1.0, 0.0, 0.0, 0.0]);
        c.sends(0);
        c.respond(0, 0, 3.0, 0.5, Outcome::Ok, 0.0, &mut m, &h);
        c.respond(0, 0, 1.0, 0.5, Outcome::SoldOut, 0.0, &mut m, &h);
        c.respond(0, 0, 9.0, 0.5, Outcome::Error, 0.0, &mut m, &h);
        c.respond(0, 1, 9.0, 0.5, Outcome::PaymentFailed, 0.0, &mut m, &h);
        assert_eq!(c.replay_mix(), [0.75, 0.25, 0.0, 0.0, 0.0]);
        // a tick with no first try keeps the last mix
        c.sends(1);
        assert_eq!(c.replay_mix(), [0.75, 0.25, 0.0, 0.0, 0.0]);
        assert_eq!(c.winners(), (3.0, 1.5));
    }
}
