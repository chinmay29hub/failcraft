//! Performance smoke (ignored by default; run with `make perf`).

mod common;

use common::{preset, request, run, scenario_file};

#[test]
#[ignore]
fn default_scenario_under_one_second() {
    let req = request(
        preset("04-conditional-update"),
        scenario_file("alibaba-2012-mini"),
        "000000000000002a",
        60_000,
    );
    let t = std::time::Instant::now();
    let r = run(&req);
    let el = t.elapsed();
    println!(
        "default scenario: {} events in {el:?}",
        r.summary.events_processed
    );
    assert!(el < std::time::Duration::from_secs(1), "{el:?}");
}
