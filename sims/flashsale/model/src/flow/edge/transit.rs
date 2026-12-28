//! Delayed edge forwarding and the buyer deadline while the request is in transit.

use std::collections::BTreeMap;
use std::rc::Rc;

use super::{Sends, ticks};
use crate::flow::client::{Client, DrawVisit, MAX_TRIES};

/// One human slice of a shared send, cut only when it is due: a challenge filter queues 32
/// slices of every tick, and holding them all cut would keep ~30x the visits in flight.
struct Lazy {
    src: Rc<Sends>,
    start: f64,
    share: f64,
    probe: usize,
    delay_ns: u64,
}

pub(super) struct Transit {
    pending: BTreeMap<usize, Sends>,
    lazy: BTreeMap<usize, Vec<Lazy>>,
    timeout_s: Option<f64>,
    timeouts: BTreeMap<usize, Sends>,
}

impl Transit {
    pub(super) fn new(timeout_s: Option<f64>) -> Self {
        Self {
            pending: BTreeMap::new(),
            lazy: BTreeMap::new(),
            timeout_s,
            timeouts: BTreeMap::new(),
        }
    }

    pub(super) fn take(&mut self, k: usize) -> Sends {
        self.cut(k);
        self.pending.remove(&k).unwrap_or_default()
    }

    /// Whether `pass_after` would only merge a human slice of `base` (nothing times out and no
    /// refresh timer reads the visits), so the slice can be cut at its due tick instead.
    pub(super) fn can_defer(&self, base: &Sends, delay_ns: u64, client: &Client) -> bool {
        let Some(timeout_s) = self.timeout_s else {
            return true;
        };
        if delay_ns == 0 {
            return true;
        }
        !client.has_refresh()
            && (0..=MAX_TRIES).all(|a| {
                let mass = if a < MAX_TRIES {
                    base.full[a] + base.replay[a]
                } else {
                    base.double_click
                };
                mass <= 0.0
                    || delay_ns < ((timeout_s - base.edge_s[a]).max(0.0) * 1e9).round() as u64
            })
    }

    /// Queue `src.scaled_from(start, share, 0, 0)` with its challenge mass in `probe`.
    pub(super) fn pass_slice_after(
        &mut self,
        k: usize,
        dt_ns: u64,
        delay_ns: u64,
        slice: (&Rc<Sends>, f64, f64, usize),
    ) {
        let (src, start, share, probe) = slice;
        let due = k.saturating_add(ticks(delay_ns, dt_ns));
        self.lazy.entry(due).or_default().push(Lazy {
            src: Rc::clone(src),
            start,
            share,
            probe,
            delay_ns,
        });
    }

    /// Merge the slices due at `due` into `pending`, in the order they were queued.
    fn cut(&mut self, due: usize) {
        let Some(lazy) = self.lazy.remove(&due) else {
            return;
        };
        // Join the slices' visits once at the end instead of after every merge.
        let mut visits = Vec::new();
        for l in &lazy {
            let mut sends = l.src.scaled_from(l.start, l.share, 0.0, 0.0);
            visits.append(&mut sends.draw_visits);
            sends.challenge[l.probe] = sends.total();
            if self.timeout_s.is_some() && l.delay_ns > 0 {
                let delay_s = l.delay_ns as f64 / 1e9;
                for a in 0..=MAX_TRIES {
                    let mass = if a < MAX_TRIES {
                        sends.full[a] + sends.replay[a]
                    } else {
                        sends.double_click
                    };
                    if mass > 0.0 {
                        sends.edge_s[a] += delay_s;
                        if a < MAX_TRIES {
                            sends.age_s[a] += delay_s;
                        }
                    }
                }
            }
            self.pending.entry(due).or_default().merge(sends);
        }
        let pending = self.pending.entry(due).or_default();
        pending.draw_visits.append(&mut visits);
        DrawVisit::coalesce(&mut pending.draw_visits);
    }

    pub(super) fn expired(&mut self, k: usize) -> Sends {
        self.timeouts.remove(&k).unwrap_or_default()
    }

    pub(super) fn pass_after(
        &mut self,
        k: usize,
        dt_ns: u64,
        delay_ns: u64,
        mut sends: Sends,
        client: &mut Client,
    ) {
        if let Some(timeout_s) = self.timeout_s
            && delay_ns > 0
        {
            client.refresh_in_transit(k, delay_ns, &mut sends);
            let dt_s = dt_ns as f64 / 1e9;
            let delay_s = delay_ns as f64 / 1e9;
            let mut live = 0.0;
            let mut timed_out = 0.0;
            let live_bots = sends.live_bots();
            if live_bots > 0.0 {
                let remaining = (timeout_s - sends.bot_edge_s).max(0.0);
                let remaining_ns = (remaining * 1e9).round() as u64;
                if delay_ns >= remaining_ns {
                    let at = k.saturating_add(ticks(remaining_ns, dt_ns));
                    let expired = self.timeouts.entry(at).or_default();
                    expired.bot += live_bots;
                    for visit in sends.bot_visits.iter_mut().filter(|v| !v.timed_out) {
                        expired.bot_visits.push(*visit);
                        visit.timed_out = true;
                    }
                    sends.orphan_bots = sends.bot;
                    sends.orphan_lottery_bots = sends.lottery_bots;
                } else {
                    sends.bot_edge_s += delay_s;
                }
            }
            for a in 0..=MAX_TRIES {
                let (full, replay) = if a < MAX_TRIES {
                    (sends.full[a], sends.replay[a])
                } else {
                    (sends.double_click, 0.0)
                };
                if full + replay <= 0.0 {
                    continue;
                }
                let remaining = (timeout_s - sends.edge_s[a]).max(0.0);
                if delay_ns >= (remaining * 1e9).round() as u64 {
                    let clock = sends.clock(a);
                    let keep_session = client.session_after_timeout(a, clock.prior_s + remaining);
                    let keep = clock.room_share * keep_session;
                    let mut expired = Sends {
                        early: sends.early,
                        ..Sends::default()
                    };
                    expired.edge_s[a] = timeout_s;
                    expired.room_share[a] = clock.room_share;
                    expired.room_until_s[a] = clock.room_until_s;
                    expired.lottery_share[a] = clock.lottery_share;
                    expired.tarpit_share[a] = clock.tarpit_share;
                    let mut unseated = Vec::new();
                    for visit in sends.draw_visits.iter_mut().filter(|v| v.live_try(a)) {
                        expired.draw_visits.push(*visit);
                        visit.timed_out = true;
                        if visit.room_until_s > 0.0
                            && let Some(mut ended) = visit.slice(keep_session, 1.0 - keep_session)
                        {
                            ended.room_until_s = 0.0;
                            if let Some(kept) = visit.slice(0.0, keep_session) {
                                *visit = kept;
                                unseated.push(ended);
                            } else {
                                *visit = ended;
                            }
                        }
                    }
                    sends.draw_visits.extend(unseated);
                    let tarpitted = if clock.lottery_share > 0.0 {
                        clock.lottery_share * clock.tarpit_share
                    } else {
                        clock.tarpit_share
                    };
                    if a < MAX_TRIES {
                        expired.full[a] = std::mem::take(&mut sends.full[a]);
                        expired.replay[a] = std::mem::take(&mut sends.replay[a]);
                        expired.age_s[a] = sends.age_s[a] + remaining;
                        expired.refresh_used[a] = sends.refresh_used[a];
                        expired.refresh_suppressed[a] = sends.refresh_suppressed[a];
                        expired.suppressed_refresh_used[a] = sends.suppressed_refresh_used[a];
                        sends.orphan(0, full, keep, clock.room_until_s);
                        sends.orphan(1, replay, keep, clock.room_until_s);
                        sends.orphan_lottery[0] += full * clock.lottery_share;
                        sends.orphan_lottery[1] += replay * clock.lottery_share;
                        sends.orphan_tarpit[0] += full * tarpitted;
                        sends.orphan_tarpit[1] += replay * tarpitted;
                    } else {
                        expired.double_click = std::mem::take(&mut sends.double_click);
                        sends.orphan(2, full, keep, clock.room_until_s);
                        sends.orphan_lottery[2] += full * clock.lottery_share;
                        sends.orphan_tarpit[2] += full * tarpitted;
                    }
                    timed_out += full + replay;
                    let at = k.saturating_add((remaining / dt_s).ceil() as usize);
                    self.timeouts.entry(at).or_default().merge(expired);
                } else {
                    live += full + replay;
                    sends.edge_s[a] += delay_s;
                    if a < MAX_TRIES {
                        sends.age_s[a] += delay_s;
                    }
                }
            }
            if timed_out > 0.0 {
                for mass in &mut sends.challenge {
                    *mass *= live / (live + timed_out);
                }
            }
        }
        let due = k.saturating_add(ticks(delay_ns, dt_ns));
        self.cut(due);
        self.pending.entry(due).or_default().merge(sends);
    }
}
