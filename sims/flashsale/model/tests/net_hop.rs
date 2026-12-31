//! The design's `http_hop_ns` (set by a calibration profile) is the network time each HTTP hop adds
//! to a core answer, in both engines; absent it stays the 1 ms default.

mod common;

use common::*;
use failcraft_schema::FlashSaleSummary;
use serde_json::{Value, json};

/// buyers → lb → checkout → pg: two HTTP hops (client entry + LB).
fn lb_design(hop_ns: Option<u64>) -> Value {
    let mut d = design(
        vec![
            buyers(),
            json!({"id": "lb", "kind": "load_balancer", "algorithm": "round_robin"}),
            checkout_box("checkout"),
            pg_box(
                "pg",
                json!({"kind": "conditional_update"}),
                "read_committed",
            ),
        ],
        &[
            ("buyers", "lb", "http"),
            ("lb", "checkout", "http"),
            ("checkout", "pg", "stock_store"),
        ],
    );
    if let Some(ns) = hop_ns {
        d["http_hop_ns"] = json!(ns);
    }
    d
}

fn latency(flow: bool, hop_ns: Option<u64>) -> (u64, u64) {
    let (d, s) = (lb_design(hop_ns), scenario(200, 1_000, 1_000));
    let raw = if flow {
        run_flow(&flow_request(d, s, 2_000)).summary.sim_summary
    } else {
        run(&request(d, s, "000000000000002a", 2_000))
            .summary
            .sim_summary
    };
    let s: FlashSaleSummary = serde_json::from_value(raw).unwrap();
    (s.latency.p50_ns, s.latency.max_ns)
}

#[test]
fn absent_http_hop_is_the_one_ms_default() {
    for flow in [false, true] {
        assert_eq!(
            latency(flow, None),
            latency(flow, Some(1_000_000)),
            "flow={flow}"
        );
    }
}

#[test]
fn http_hop_adds_hops_times_delta_in_both_engines() {
    for flow in [false, true] {
        let (base, _) = latency(flow, None);
        let (slow, _) = latency(flow, Some(4_000_000));
        // two hops × (4 ms − 1 ms); the histogram keeps 3 significant digits
        let want = base + 2 * 3_000_000;
        assert!(
            slow.abs_diff(want) <= want / 1000,
            "flow={flow}: {base} → {slow}"
        );
    }
}

#[test]
fn http_hop_over_one_second_is_rejected() {
    let req = request(
        lb_design(Some(1_000_000_001)),
        scenario(1, 10, 100),
        "000000000000002a",
        2_000,
    );
    let err = try_build(&req).err().unwrap();
    assert!(err.contains("http_hop_ns"), "{err}");
}
