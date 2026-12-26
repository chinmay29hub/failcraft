//! P9 broker selection: Redpanda speaks Kafka's protocol, so choosing it changes no result;
//! it is only valid next to a Kafka broker.

mod common;

use common::*;
use serde_json::json;

fn run_kafka(tech: Option<&str>) -> Run {
    let mut d = async_design(kafka(6, "sku", "classic", "after_process", "group"));
    if let Some(t) = tech {
        d["boxes"][3]["tech"] = json!(t);
    }
    go(d, scenario(300, 100, 1000), 20_000)
}

#[test]
fn redpanda_equals_kafka() {
    let (a, b) = (run_kafka(None), run_kafka(Some("redpanda")));
    assert_eq!(a.summary.result_hash, b.summary.result_hash);
    assert_eq!(a.summary.output_hash, b.summary.output_hash);
}

#[test]
fn redpanda_needs_a_kafka_broker() {
    let mut d = async_design(nats(30_000, 5, 1000));
    d["boxes"][3]["tech"] = json!("redpanda");
    let req = request(d, scenario(10, 10, 100), "000000000000002a", 1000);
    assert_eq!(
        try_build(&req).err().expect("rejected"),
        "q: tech redpanda needs a kafka broker"
    );
}
