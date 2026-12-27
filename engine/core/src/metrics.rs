//! Bucketed metrics with Prometheus-style IDs.
//!
//! Register each metric once (`counter`, `gauge`, `histogram`, e.g. in `Model::init`) and record
//! through the returned handle: recording is a `Vec` index, and string IDs are only read when a
//! bucket closes.
//!
//! Buckets are `[k*bucket_ns, (k+1)*bucket_ns)`. Counters and histograms reset each bucket and
//! appear in a bucket only if recorded in it; gauges carry their last value forward.

use crate::{SimTime, TraceHasher};
use failcraft_schema::{BucketSnapshot, HistSummary};
use hdrhistogram::Histogram;

/// Label values are assumed to be controlled identifiers and are not escaped.
///
/// `name{k="v",...}` with labels sorted by key; just `name` when there are none.
pub fn metric_id(name: &str, labels: &[(&str, &str)]) -> String {
    if labels.is_empty() {
        return name.to_string();
    }
    let mut sorted = labels.to_vec();
    sorted.sort();
    let body: Vec<String> = sorted.iter().map(|(k, v)| format!("{k}=\"{v}\"")).collect();
    format!("{name}{{{}}}", body.join(","))
}

/// Handle to a registered counter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CounterId(u32);

/// Handle to a registered gauge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GaugeId(u32);

/// Handle to a registered histogram.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HistId(u32);

#[derive(Debug)]
pub struct Metrics {
    bucket_ns: u64,
    start_ns: u64,
    /// `None` until incremented in the current bucket.
    counters: Vec<(String, Option<u64>)>,
    /// `None` until first set; then carried across buckets.
    gauges: Vec<(String, Option<f64>)>,
    /// Kept across buckets and reset after each close.
    hists: Vec<(String, Histogram<u64>)>,
    closed: Vec<BucketSnapshot>,
    /// FNV-1a over the JSON of every closed bucket, in close order.
    buckets_hash: TraceHasher,
}

/// Index of `id` in `slots`, appending it with `new()` on first use.
fn slot<T>(slots: &mut Vec<(String, T)>, id: &str, new: impl FnOnce() -> T) -> u32 {
    let i = match slots.iter().position(|(name, _)| name == id) {
        Some(i) => i,
        None => {
            slots.push((id.to_owned(), new()));
            slots.len() - 1
        }
    };
    i as u32
}

impl Metrics {
    /// `bucket_ns` of 0 is clamped to 1.
    pub fn new(bucket_ns: u64) -> Self {
        Self {
            bucket_ns: bucket_ns.max(1),
            start_ns: 0,
            counters: Vec::new(),
            gauges: Vec::new(),
            hists: Vec::new(),
            closed: Vec::new(),
            buckets_hash: TraceHasher::new(),
        }
    }

    /// Registers counter `id` (idempotent: the same ID gives the same handle).
    pub fn counter(&mut self, id: &str) -> CounterId {
        CounterId(slot(&mut self.counters, id, || None))
    }

    /// Registers gauge `id` (idempotent).
    pub fn gauge(&mut self, id: &str) -> GaugeId {
        GaugeId(slot(&mut self.gauges, id, || None))
    }

    /// Registers histogram `id` (idempotent): 3 significant figures, auto-resizing.
    pub fn histogram(&mut self, id: &str) -> HistId {
        HistId(slot(&mut self.hists, id, || {
            Histogram::new(3).expect("3 sigfig is valid")
        }))
    }

    /// Closes every bucket whose end is <= `now`, empty ones included.
    pub fn advance_to(&mut self, now: SimTime) {
        while let Some(end) = self.start_ns.checked_add(self.bucket_ns) {
            if end > now.as_ns() {
                break;
            }
            self.close(end);
        }
    }

    pub fn inc(&mut self, c: CounterId, n: u64) {
        let v = &mut self.counters[c.0 as usize].1;
        *v = Some(v.unwrap_or(0).saturating_add(n));
    }

    /// Non-finite values are a model bug: they assert in debug builds and are skipped in
    /// release (the gauge keeps its last value), so NaN/inf never reach the output.
    pub fn set_gauge(&mut self, g: GaugeId, v: f64) {
        let (id, value) = &mut self.gauges[g.0 as usize];
        debug_assert!(v.is_finite(), "gauge {id} set to {v}");
        if v.is_finite() {
            *value = Some(v);
        }
    }

    pub fn observe_ns(&mut self, h: HistId, v: u64) {
        let h = &mut self.hists[h.0 as usize].1;
        // `record` auto-resizes; `saturating_record` alone would clamp at the current range.
        if h.record(v).is_err() {
            h.saturating_record(v);
        }
    }

    /// Records `n` samples of `v` (a weighted observation); `n == 0` is a no-op.
    pub fn observe_ns_n(&mut self, h: HistId, v: u64, n: u64) {
        if n == 0 {
            return;
        }
        let h = &mut self.hists[h.0 as usize].1;
        if h.record_n(v, n).is_err() {
            h.saturating_record_n(v, n);
        }
    }

    /// Returns (and forgets) all buckets closed so far.
    pub fn take_closed(&mut self) -> Vec<BucketSnapshot> {
        std::mem::take(&mut self.closed)
    }

    /// Closes all buckets ending <= `end`, then the partial one with
    /// `end_ns = end` (skipped if it would be zero-length), and returns all closed.
    pub fn finish(&mut self, end: SimTime) -> Vec<BucketSnapshot> {
        self.advance_to(end);
        if end.as_ns() > self.start_ns {
            self.close(end.as_ns());
        }
        self.take_closed()
    }

    /// FNV-1a state over the JSON of every bucket closed so far.
    pub(crate) fn buckets_hash(&self) -> &TraceHasher {
        &self.buckets_hash
    }

    fn close(&mut self, end_ns: u64) {
        let snap = BucketSnapshot {
            start_ns: self.start_ns,
            end_ns,
            counters: self
                .counters
                .iter_mut()
                .filter_map(|(id, v)| Some((id.clone(), v.take()?)))
                .collect(),
            gauges: self
                .gauges
                .iter()
                .filter_map(|(id, v)| Some((id.clone(), (*v)?)))
                .collect(),
            histograms: self
                .hists
                .iter_mut()
                .filter(|(_, h)| !h.is_empty())
                .map(|(id, h)| {
                    let s = {
                        // One pass over the counts; same values as three `value_at_quantile`s.
                        let mut q = h.value_at_quantiles([0.50, 0.95, 0.99]);
                        HistSummary {
                            count: h.len(),
                            p50_ns: q.next().unwrap_or(0),
                            p95_ns: q.next().unwrap_or(0),
                            p99_ns: q.next().unwrap_or(0),
                            max_ns: h.max(),
                        }
                    };
                    h.reset();
                    (id.clone(), s)
                })
                .collect(),
        };
        // Writing into a hasher cannot fail, and a snapshot always serializes.
        serde_json::to_writer(&mut self.buckets_hash, &snap).expect("bucket serializes");
        self.closed.push(snap);
        self.start_ns = end_ns;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fnv1a64;

    #[test]
    fn metric_id_sorts_labels() {
        assert_eq!(
            metric_id("requests_total", &[("outcome", "ok"), ("box", "lb")]),
            r#"requests_total{box="lb",outcome="ok"}"#
        );
        assert_eq!(metric_id("queue_depth", &[]), "queue_depth");
    }

    #[test]
    fn registration_is_idempotent_per_id() {
        let mut m = Metrics::new(100);
        let (a, b) = (m.counter("a"), m.counter("b"));
        assert_ne!(a, b);
        assert_eq!(m.counter("a"), a);
        assert_eq!(m.gauge("g"), m.gauge("g"));
        assert_eq!(m.histogram("h"), m.histogram("h"));
    }

    #[test]
    fn counters_split_by_bucket_and_gauges_carry() {
        let mut m = Metrics::new(100);
        let (c, g, z) = (m.counter("c"), m.gauge("g"), m.counter("zero"));
        m.inc(c, 1);
        m.inc(z, 0); // touched, so present with 0
        m.set_gauge(g, 3.0);
        m.advance_to(SimTime(150));
        m.inc(c, 2);
        m.advance_to(SimTime(320));
        let b = m.take_closed();
        assert_eq!(b.len(), 3);
        assert_eq!(
            (b[0].start_ns, b[0].end_ns, b[0].counters["c"]),
            (0, 100, 1)
        );
        assert_eq!(b[0].counters["zero"], 0);
        assert_eq!(b[1].counters["c"], 2);
        assert!(!b[1].counters.contains_key("zero"));
        assert!(!b[2].counters.contains_key("c"));
        assert_eq!(b[2].gauges["g"], 3.0);
    }

    #[test]
    fn unset_metrics_stay_out_of_snapshots() {
        let mut m = Metrics::new(100);
        m.counter("c");
        m.gauge("g");
        m.histogram("h");
        let b = m.finish(SimTime(100));
        assert!(b[0].counters.is_empty() && b[0].gauges.is_empty() && b[0].histograms.is_empty());
    }

    #[test]
    fn observe_ns_n_records_weighted_counts() {
        let mut m = Metrics::new(1_000_000_000);
        let h = m.histogram("h");
        m.observe_ns_n(h, 1_000, 3);
        m.observe_ns_n(h, 9_000, 1);
        m.observe_ns_n(h, 5, 0);
        let s = &m.finish(SimTime(10))[0].histograms["h"];
        assert_eq!(s.count, 4);
        assert!((999..=1_001).contains(&s.p50_ns));
        assert!(s.max_ns.abs_diff(9_000) <= 9);
    }

    #[test]
    fn histogram_percentiles() {
        let mut m = Metrics::new(1_000_000_000);
        let lat = m.histogram("lat");
        for v in 1..=1000u64 {
            m.observe_ns(lat, v * 1_000);
        }
        let h = &m.finish(SimTime(10))[0].histograms["lat"];
        assert_eq!(h.count, 1000);
        assert!((h.p50_ns as i64 - 500_000).abs() <= 1_000);
        assert!((h.p99_ns as i64 - 990_000).abs() <= 1_000);
    }

    #[test]
    fn reused_histogram_matches_a_fresh_one() {
        let mut m = Metrics::new(100);
        let lat = m.histogram("lat");
        for v in [5_000_000_000, 7, 900] {
            m.observe_ns(lat, v); // bucket 0 grows the histogram's range
        }
        m.advance_to(SimTime(100));
        let small = [3u64, 40, 41, 500, 777, 1_234, 99_999];
        for v in small {
            m.observe_ns(lat, v);
        }
        let reused = m.finish(SimTime(200))[1].histograms["lat"].clone();
        let mut fresh = Metrics::new(100);
        let lat = fresh.histogram("lat");
        for v in small {
            fresh.observe_ns(lat, v);
        }
        assert_eq!(reused, fresh.finish(SimTime(100))[0].histograms["lat"]);
    }

    #[test]
    #[cfg_attr(debug_assertions, should_panic(expected = "gauge g set to NaN"))]
    fn non_finite_gauge_is_skipped() {
        let mut m = Metrics::new(100);
        let g = m.gauge("g");
        m.set_gauge(g, 2.0);
        m.set_gauge(g, f64::NAN);
        m.set_gauge(g, f64::INFINITY);
        assert_eq!(m.finish(SimTime(100))[0].gauges["g"], 2.0);
    }

    #[test]
    fn closed_buckets_are_hashed_as_their_json() {
        let mut m = Metrics::new(100);
        let (c, g) = (m.counter("c"), m.gauge("g"));
        m.inc(c, 4);
        m.set_gauge(g, 0.5);
        let b = m.finish(SimTime(250));
        let json: Vec<u8> = b
            .iter()
            .flat_map(|b| serde_json::to_vec(b).unwrap())
            .collect();
        assert_eq!(m.buckets_hash().finish(), fnv1a64(&json));
    }

    #[test]
    fn finish_closes_partial_bucket() {
        let mut m = Metrics::new(100);
        let c = m.counter("c");
        m.inc(c, 1);
        let b = m.finish(SimTime(42));
        assert_eq!((b.len(), b[0].end_ns), (1, 42));
    }

    #[test]
    fn finish_never_emits_zero_length_bucket() {
        let mut m = Metrics::new(100);
        let c = m.counter("c");
        m.inc(c, 1);
        let b = m.finish(SimTime(200));
        assert_eq!(b.len(), 2);
        assert_eq!((b[1].start_ns, b[1].end_ns), (100, 200));
        let mut m = Metrics::new(100);
        let c = m.counter("c");
        m.inc(c, 1);
        m.advance_to(SimTime(100));
        let b = m.finish(SimTime(100));
        assert_eq!(b.len(), 1);
        assert_eq!(b[0].end_ns, 100);
    }
}
