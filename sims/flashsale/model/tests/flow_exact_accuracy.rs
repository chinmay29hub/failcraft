//! Flow's race and false-sold-out estimates against the mean of the exact engine over seeds 1..=16.

mod common;

use common::{flow_request, preset, request, run, run_flow, scenario_file, summary};
use failcraft_schema::{CheckId, FlashSaleSummary};

fn check_value(s: &FlashSaleSummary, id: CheckId) -> (f64, f64, f64) {
    let c = s.checks.iter().find(|c| c.id == id).expect("check");
    // exact output carries no interval
    let u = c.uncertainty.unwrap_or(failcraft_schema::Uncertainty {
        lo: c.value,
        hi: c.value,
    });
    (c.value, u.lo, u.hi)
}

#[test]
fn flow_lands_on_the_exact_mean() {
    // (preset, check, tolerance): 08's exact spread is wide (sd 24 on a mean of 34)
    for (stem, id, rel) in [
        ("01-naive-rmw", CheckId::Oversold, 0.15),
        ("07-bucketed", CheckId::Undersold, 0.15),
        ("08-redis-queue", CheckId::Undersold, 0.25),
    ] {
        let scenario = scenario_file("alibaba-2012-mini");
        let exact: f64 = (1..=16u64)
            .map(|seed| {
                let req = request(
                    preset(stem),
                    scenario.clone(),
                    &format!("{seed:016x}"),
                    60_000,
                );
                check_value(&summary(&run(&req)), id).0
            })
            .sum::<f64>()
            / 16.0;
        let flow = run_flow(&flow_request(preset(stem), scenario, 60_000));
        let flow: FlashSaleSummary = serde_json::from_value(flow.summary.sim_summary).unwrap();
        let (point, lo, hi) = check_value(&flow, id);
        assert!(
            (point - exact).abs() <= rel * exact,
            "{stem}: flow {point:.1} vs exact mean {exact:.1}"
        );
        assert!(
            lo <= exact && exact <= hi,
            "{stem}: exact {exact:.1} outside [{lo:.1}, {hi:.1}]"
        );
    }
}
