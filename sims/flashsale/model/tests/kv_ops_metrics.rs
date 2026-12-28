//! `kv_ops_total{box,cmd,outcome}` on the stock cache of preset 08, in both engines.

mod common;

use common::{flow_request, preset, request, run, run_flow, scenario_file, set};
use serde_json::json;
use std::collections::BTreeMap;

fn ops(counters: &BTreeMap<String, u64>, cmd: &str, outcome: &str) -> u64 {
    let id = format!(r#"kv_ops_total{{box="kv",cmd="{cmd}",outcome="{outcome}"}}"#);
    counters.get(&id).copied().unwrap_or(0)
}

fn requests(counters: &BTreeMap<String, u64>, outcome: &str) -> u64 {
    counters[&format!(r#"requests_total{{box="kv",outcome="{outcome}"}}"#)]
}

#[test]
fn stock_commands_are_counted_by_command_and_outcome() {
    for (strategy, cmd) in [
        (json!({"kind": "lua_reservation"}), "reserve"),
        (json!({"kind": "kv_decr"}), "decr"),
    ] {
        let mut design = preset("08-redis-queue");
        set(&mut design, "/boxes/3/strategy", strategy);
        let scenario = scenario_file("alibaba-2012-mini");
        let exact = run(&request(
            design.clone(),
            scenario.clone(),
            "000000000000002a",
            60_000,
        ));
        let flow = run_flow(&flow_request(design, scenario, 60_000));
        for (engine, c) in [("exact", &exact.counters), ("flow", &flow.counters)] {
            let (won, lost) = (ops(c, cmd, "reserved"), ops(c, cmd, "sold_out"));
            assert!(
                won >= 500 && lost > 0,
                "{engine} {cmd}: {won} won, {lost} sold out"
            );
            // a reply still in flight when the run ends is the only gap
            assert!(won.abs_diff(requests(c, "reserved")) <= 2, "{engine} {cmd}");
            assert!(won + lost >= requests(c, "reserved") + requests(c, "sold_out"));
        }
        // 5% of buyers double-click: each loser's claim is returned with an INCR
        assert!(ops(&exact.counters, "incr", "ok") > 0);
    }
}
