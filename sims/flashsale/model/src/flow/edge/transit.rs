//! Delayed edge forwarding and the buyer deadline while the request is in transit.

use std::collections::BTreeMap;

use super::{Sends, ticks};
use crate::flow::client::{Client, MAX_TRIES};

pub(super) struct Transit {
    pending: BTreeMap<usize, Sends>,
    timeout_s: Option<f64>,
    timeouts: BTreeMap<usize, Sends>,
}

impl Transit {
    pub(super) fn new(timeout_s: Option<f64>) -> Self {
        Self {
            pending: BTreeMap::new(),
            timeout_s,
            timeouts: BTreeMap::new(),
        }
    }

    pub(super) fn take(&mut self, k: usize) -> Sends {
        self.pending.remove(&k).unwrap_or_default()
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
        self.pending
            .entry(k.saturating_add(ticks(delay_ns, dt_ns)))
            .or_default()
            .merge(sends);
    }
}
