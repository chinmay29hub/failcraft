//! The lesson of a seed-sensitive preset must show on the default seed and on seeds 1..=8.

mod common;

use common::{k8s_preset_request, preset, request, run, scenario_file, summary};
use failcraft_schema::{CheckId, CheckStatus};

const SEEDS: [&str; 9] = [
    "000000000000002a",
    "0000000000000001",
    "0000000000000002",
    "0000000000000003",
    "0000000000000004",
    "0000000000000005",
    "0000000000000006",
    "0000000000000007",
    "0000000000000008",
];

#[test]
fn redis_queue_fails_undersold_on_every_seed() {
    for seed in SEEDS {
        let req = request(
            preset("08-redis-queue"),
            scenario_file("alibaba-2012-mini"),
            seed,
            60_000,
        );
        let s = summary(&run(&req));
        let check = s
            .checks
            .iter()
            .find(|c| c.id == CheckId::Undersold)
            .expect("undersold check");
        assert_eq!(check.status, CheckStatus::Fail, "seed {seed}: {check:?}");
        assert!(check.value >= 5.0, "seed {seed}: undersold {}", check.value);
    }
}

#[test]
fn rolling_headroom_incident_shows_on_every_seed() {
    let bad = |r: &common::Run, from_ns: u64, to_ns: u64| -> u64 {
        r.buckets
            .iter()
            .filter(|b| from_ns <= b.start_ns && b.start_ns < to_ns)
            .flat_map(|b| {
                ["error", "timeout"].map(|o| {
                    b.counters
                        .get(&format!(r#"requests_total{{box="buyers",outcome="{o}"}}"#))
                        .copied()
                        .unwrap_or(0)
                })
            })
            .sum()
    };
    for seed in SEEDS {
        let mut req = k8s_preset_request("12-k8s-rolling-headroom");
        req.seed = seed.parse().unwrap();
        let r = run(&req);
        let p99_ms = summary(&r).latency.p99_ns / 1_000_000;
        let (before, after) = (
            bad(&r, 0, 30_000_000_000),
            bad(&r, 30_000_000_000, 120_000_000_000),
        );
        assert!(p99_ms >= 1_000, "seed {seed}: p99 {p99_ms} ms");
        // two new pods start side by side (25%/25% of 4), so the dip is shorter than one pod at
        // a time: 6-48k failures over seeds 1-8 and 2a, none before the rollout
        assert!(
            after >= 5_000,
            "seed {seed}: {after} failed after the rollout"
        );
        assert!(
            after > 5 * before.max(1),
            "seed {seed}: {before} before, {after} after"
        );
    }
}
