use std::collections::BTreeMap;
use std::ops::Range;

/// Sweep the ticket ranges at draw time to find how many entries each identity holds.
pub(super) struct Tickets<K>(BTreeMap<K, Vec<(f64, i32)>>);

impl<K: Ord> Tickets<K> {
    pub(super) fn new() -> Self {
        Self(BTreeMap::new())
    }

    pub(super) fn add(&mut self, key: K, from: f64, to: f64) {
        self.0.entry(key).or_default().extend([(from, 1), (to, -1)]);
    }

    pub(super) fn draw(self, total: f64, drawn: f64) -> Selection<K> {
        Selection(
            self.0
                .into_iter()
                .map(|(key, mut points)| {
                    points.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
                    let mut selected = Vec::new();
                    let mut previous = points[0].0;
                    let mut copies = 0;
                    for (at, change) in points {
                        if at > previous && copies > 0 {
                            let share = winner_share(total, drawn, copies);
                            selected.push((previous..at, share));
                        }
                        previous = at;
                        copies += change;
                    }
                    (key, selected)
                })
                .collect(),
        )
    }
}

pub(super) struct Selection<K>(BTreeMap<K, Vec<(Range<f64>, f64)>>);

impl<K: Ord> Selection<K> {
    pub(super) fn parts(
        &self,
        key: K,
        from: f64,
        to: f64,
    ) -> impl Iterator<Item = (Range<f64>, f64)> + '_ {
        let ranges = self.0.get(&key).map_or(&[][..], Vec::as_slice);
        let start = ranges.partition_point(|(span, _)| span.end <= from);
        ranges[start..]
            .iter()
            .take_while(move |(span, _)| span.start < to)
            .map(move |(span, share)| (span.start.max(from)..span.end.min(to), *share))
    }
}

fn winner_share(total: f64, drawn: f64, copies: i32) -> f64 {
    // The identity wins once if any of its tickets appears in the sample. Count
    // the chance that all its tickets are outside the sample, without replacement.
    let losing = total - drawn;
    if f64::from(copies - 1) >= losing {
        return 1.0;
    }
    let mut win = 0.0;
    for j in 0..copies {
        win += (1.0 - win) * (drawn / (total - f64::from(j)));
    }
    win
}
