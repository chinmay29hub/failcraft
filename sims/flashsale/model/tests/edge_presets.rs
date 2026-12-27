//! Qualitative P2c preset guarantees and `flashsale-traffic-edge.json` golden source.

mod common;

use common::{
    counter, drop_box, max_gauge, preset, push_link, request, run, scenario_file, summary,
};
use failcraft_schema::{CheckId, CheckStatus, RunRequest};
use serde_json::{Value, json};

const SEED: &str = "000000000000002a";
const DURATION_MS: u64 = 60_000;
const EDGE_GOLDEN: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../testdata/goldens/flashsale-traffic-edge.json"
);

#[test]
fn preset09_room_beats_no_room() {
    let kylie = scenario_file("kylie-2016-mini");
    let with_room = run(&request(
        preset("09-waiting-room"),
        kylie.clone(),
        SEED,
        DURATION_MS,
    ));

    let mut no_room_design = preset("09-waiting-room");
    drop_box(&mut no_room_design, "room");
    push_link(&mut no_room_design, "cdn", "lb", "http");
    let without_room = run(&request(no_room_design, kylie, SEED, DURATION_MS));

    let q_with = max_gauge(&with_room, "queue_depth{box=\"checkout\"}");
    let q_without = max_gauge(&without_room, "queue_depth{box=\"checkout\"}");
    assert!(
        q_with < q_without,
        "expected waiting room to cut checkout queue peak: with={q_with}, without={q_without}"
    );

    let fairness = summary(&with_room)
        .checks
        .into_iter()
        .find(|c| c.id == CheckId::Fairness)
        .unwrap();
    assert_eq!(fairness.status, CheckStatus::Pass, "{fairness:?}");
    assert!(fairness.value >= 0.9, "fairness={}", fairness.value);
}

#[test]
fn preset10_filter_cuts_bot_units() {
    let snkrs = scenario_file("snkrs-draw-mini");
    let with_filter = run(&request(
        preset("10-lottery"),
        snkrs.clone(),
        SEED,
        DURATION_MS,
    ));

    let mut no_filter_design = preset("10-lottery");
    drop_box(&mut no_filter_design, "filter");
    push_link(&mut no_filter_design, "buyers", "limiter", "http");
    push_link(&mut no_filter_design, "bots", "limiter", "http");
    let without_filter = run(&request(no_filter_design, snkrs, SEED, DURATION_MS));

    let bots_with = counter(&with_filter, "bot_orders_confirmed_total{sku=\"sku-0\"}");
    let bots_without = counter(&without_filter, "bot_orders_confirmed_total{sku=\"sku-0\"}");
    assert!(
        bots_with < bots_without,
        "expected bot filter to cut confirmed bot orders: with={bots_with}, without={bots_without}"
    );
}

fn edge_golden_cases() -> Vec<(String, RunRequest)> {
    vec![
        (
            "preset-09-waiting-room-kylie-seed42".into(),
            request(
                preset("09-waiting-room"),
                scenario_file("kylie-2016-mini"),
                SEED,
                DURATION_MS,
            ),
        ),
        (
            "preset-10-lottery-snkrs-seed42".into(),
            request(
                preset("10-lottery"),
                scenario_file("snkrs-draw-mini"),
                SEED,
                DURATION_MS,
            ),
        ),
        (
            "preset-04-flipkart-skew-seed42".into(),
            request(
                preset("04-conditional-update"),
                scenario_file("flipkart-2014-mini"),
                SEED,
                DURATION_MS,
            ),
        ),
        (
            "preset-04-faults-seed42".into(),
            request(
                preset("04-conditional-update"),
                scenario_file("alibaba-2012-faults"),
                SEED,
                DURATION_MS,
            ),
        ),
    ]
}

#[test]
fn edge_golden_requests_match_their_sources() {
    let file: Value = serde_json::from_str(&std::fs::read_to_string(EDGE_GOLDEN).unwrap()).unwrap();
    let cases = file["cases"].as_array().unwrap();
    let want = edge_golden_cases();
    assert_eq!(cases.len(), want.len());
    for (c, (name, req)) in cases.iter().zip(want) {
        assert_eq!(c["name"], name.as_str());
        assert_eq!(
            c["request"],
            serde_json::to_value(req).unwrap(),
            "{name}: edge golden drifted from its source"
        );
    }
}

/// Writes the edge golden file with `name` and `request` only; `make goldens` fills in the hashes.
#[test]
#[ignore]
fn write_edge_golden_skeleton() {
    let cases: Vec<Value> = edge_golden_cases()
        .into_iter()
        .map(|(name, req)| json!({"name": name, "request": req}))
        .collect();
    let mut out = serde_json::to_string_pretty(&json!({"cases": cases})).unwrap();
    out.push('\n');
    std::fs::write(EDGE_GOLDEN, out).unwrap();
}
