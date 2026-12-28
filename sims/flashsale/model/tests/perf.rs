//! Performance smoke (ignored by default; run with `make perf`).

mod common;

use common::{giant_request, k8s_preset_request, preset, request, run, run_flow, scenario_file};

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

#[test]
#[ignore]
fn preset_08_under_one_second() {
    let req = request(
        preset("08-redis-queue"),
        scenario_file("alibaba-2012-mini"),
        "000000000000002a",
        60_000,
    );
    let t = std::time::Instant::now();
    let r = run(&req);
    let el = t.elapsed();
    println!("preset 08: {} events in {el:?}", r.summary.events_processed);
    assert!(el < std::time::Duration::from_secs(1), "{el:?}");
}

#[test]
#[ignore]
fn heaviest_k8s_preset_under_three_seconds() {
    for stem in ["11-k8s-hpa-spike", "16-k8s-liveness-db"] {
        let req = k8s_preset_request(stem);
        let t = std::time::Instant::now();
        let r = run(&req);
        let el = t.elapsed();
        println!("{stem}: {} events in {el:?}", r.summary.events_processed);
        assert!(el < std::time::Duration::from_secs(3), "{stem} {el:?}");
    }
}

#[test]
#[ignore]
fn preset09_and_10_finish_under_a_second() {
    for (stem, scenario) in [
        ("09-waiting-room", "kylie-2016-mini"),
        ("10-lottery", "snkrs-draw-mini"),
    ] {
        let req = request(
            preset(stem),
            scenario_file(scenario),
            "000000000000002a",
            60_000,
        );
        let start = std::time::Instant::now();
        let result = run(&req);
        let elapsed = start.elapsed();
        println!(
            "{stem}: {} events in {elapsed:?}",
            result.summary.events_processed
        );
        assert!(!result.summary.truncated, "{stem} truncated");
        assert!(
            elapsed < std::time::Duration::from_secs(1),
            "{stem}: {elapsed:?}"
        );
    }
}

#[test]
#[ignore]
fn flow_giant_under_two_seconds() {
    let timings = ["double11-peak", "double11-2012", "double11-waves"].map(|id| {
        let request = giant_request(id);
        let start = std::time::Instant::now();
        let run = run_flow(&request);
        let elapsed = start.elapsed();
        println!(
            "{id}: {} events in {elapsed:?}",
            run.summary.events_processed
        );
        assert!(!run.summary.truncated, "{id} truncated");
        (id, elapsed)
    });
    for (id, elapsed) in timings {
        assert!(
            elapsed < std::time::Duration::from_secs(2),
            "{id}: {elapsed:?}"
        );
    }
}

#[test]
#[ignore]
fn flow_lottery_stays_under_four_seconds() {
    let request = common::flow_request(
        preset("10-lottery"),
        scenario_file("snkrs-draw-mini"),
        60_000,
    );
    let start = std::time::Instant::now();
    let run = run_flow(&request);
    let elapsed = start.elapsed();
    println!(
        "flow 10-lottery: {} events in {elapsed:?}",
        run.summary.events_processed
    );
    assert!(!run.summary.truncated);
    // ~2.3 s release on an idle machine; the rest is fragment count (8000 origins x 33 visits x 32 probes)
    assert!(elapsed < std::time::Duration::from_secs(4), "{elapsed:?}");
}
