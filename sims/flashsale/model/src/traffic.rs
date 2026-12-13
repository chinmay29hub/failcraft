//! D5 & D16: deterministic per-identity traits (clock skew, screening, lottery notify)
//! derived without shifting any existing per-buyer or per-bot stream.

use failcraft_engine_core::rand_core::{Rng, SeedableRng};
use failcraft_engine_core::{RngStreams, Xoshiro256PlusPlus, splitmix64, unit_f64};
use failcraft_schema::{SaleSpec, Scenario, Seed};

use crate::model::{MS, arrival_ns};

pub(crate) const TAG_CLOCK: u64 = 1;
#[allow(dead_code)]
pub(crate) const TAG_SCREEN: u64 = 2;
#[allow(dead_code)]
pub(crate) const TAG_NOTIFY: u64 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlannedBot {
    pub bot: u32,
    pub arrive_ns: u64,
}

/// D7: each bot's arrival time from stream `bots/arrivals` in bot order.
pub fn bot_schedule(scenario: &Scenario, seed: Seed) -> Vec<PlannedBot> {
    let Some(ref bt) = scenario.bots else {
        return Vec::new();
    };
    let streams = RngStreams::new(seed.0);
    let mut arrivals = streams.stream("bots/arrivals");
    (0..bt.count)
        .map(|bot| PlannedBot {
            bot,
            arrive_ns: arrival_ns(&bt.arrival, bot, unit_f64(&mut arrivals)),
        })
        .collect()
}

/// Independent RNG for `(identity, tag)` without touching `arrivals` or `buyer/{i}`.
pub(crate) fn trait_rng(seed: Seed, identity: u32, tag: u64) -> Xoshiro256PlusPlus {
    Xoshiro256PlusPlus::seed_from_u64(splitmix64(
        seed.0 ^ splitmix64((tag << 32) | u64::from(identity)),
    ))
}

/// D5: returns `(send_ns, honest_ns)` given un-gated time `t = arrive_ns + think`.
pub(crate) fn skewed_send_and_honest(
    t: u64,
    sale: Option<&SaleSpec>,
    seed: Seed,
    buyer: u32,
) -> (u64, u64) {
    let Some(s) = sale else {
        return (t, t);
    };
    let start = u64::from(s.start_ms) * MS;
    let honest = t.max(start);
    let skew_max = u64::from(s.clock_skew_max_ms) * MS;
    if skew_max == 0 {
        return (honest, honest);
    }
    let mut r = trait_rng(seed, buyer, TAG_CLOCK);
    let span = 2 * skew_max + 1;
    let skew = (r.next_u64() % span) as i64 - skew_max as i64;
    let shifted = if skew >= 0 {
        start.saturating_sub(skew as u64)
    } else {
        start.saturating_add((-skew) as u64)
    };
    (t.max(shifted), honest)
}
