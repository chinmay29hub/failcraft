mod common;

use common::{
    Run, async_design, counter, gauge_last, go, kafka, max_gauge, scenario, set, streams,
    worker_patch,
};
use serde_json::{Value, json};

fn k(key: &str, rebalance: &str, commit: &str, consumer: &str) -> Value {
    kafka(6, key, rebalance, commit, consumer)
}

fn wide_workers(d: &mut Value) {
    set(d, "/boxes/4/replicas", json!(3));
    set(d, "/boxes/4/concurrency", json!(4));
}

fn last_ok_ns(r: &Run) -> u64 {
    r.buckets
        .iter()
        .filter(|b| {
            b.counters
                .contains_key(r#"requests_total{box="worker",outcome="ok"}"#)
        })
        .map(|b| b.start_ns)
        .max()
        .unwrap()
}

#[test]
fn sku_key_makes_one_hot_partition() {
    let lag = |key| {
        let mut d = async_design(k(key, "consumer", "after_process", "group"));
        wide_workers(&mut d);
        max_gauge(
            &go(d, scenario(2000, 2000, 200), 60_000),
            r#"consumer_lag{box="q"}"#,
        )
    };
    assert!(lag("sku") > 5.0 * lag("order"));
}

#[test]
fn classic_rebalance_stops_every_partition() {
    let drain = |rb| {
        let mut d = async_design(k("order", rb, "after_process", "group"));
        wide_workers(&mut d);
        worker_patch(&mut d, 0.05, 1000, 0.0, true, 5_000_000);
        let r = go(d, scenario(2000, 2000, 200), 60_000);
        assert!(counter(&r, r#"rebalances_total{box="q"}"#) > 0);
        last_ok_ns(&r)
    };
    assert!(drain("classic") > drain("consumer"));
}

#[test]
fn committing_before_processing_loses_messages_on_crash() {
    let lost = |commit| {
        let mut d = async_design(k("order", "consumer", commit, "group"));
        worker_patch(&mut d, 0.1, 500, 0.0, true, 5_000_000);
        let r = go(d, scenario(400, 400, 200), 60_000);
        counter(&r, r#"published_total{box="q"}"#) - r.engine.model().stock_view(0).confirmed
    };
    assert!(lost("before_process") > 0);
    assert_eq!(lost("after_process"), 0);
}

#[test]
fn poison_on_kafka_group_blocks_partition_until_duration() {
    let mut d = async_design(k("order", "consumer", "after_process", "group"));
    worker_patch(&mut d, 0.0, 100, 1.0, true, 1_000_000);
    let r = go(d, scenario(50, 50, 100), 10_000);
    assert!(!r.summary.truncated);
    assert!(gauge_last(&r, r#"consumer_lag{box="q"}"#).unwrap() > 0.0);
}

#[test]
fn share_groups_dead_letter_after_five_deliveries() {
    let mut d = async_design(k("order", "consumer", "after_process", "share"));
    worker_patch(&mut d, 0.0, 100, 1.0, true, 1_000_000);
    let r = go(d, scenario(20, 20, 100), 60_000);
    let published = counter(&r, r#"published_total{box="q"}"#);
    assert_eq!(counter(&r, r#"dead_letters_total{box="q"}"#), published);
    assert_eq!(counter(&r, r#"redeliveries_total{box="q"}"#), 4 * published);
}

#[test]
fn autoclaim_recovers_a_dead_consumers_pel() {
    let mut d = async_design(streams(100, 50));
    set(&mut d, "/boxes/4/replicas", json!(4));
    worker_patch(&mut d, 0.03, 30_000, 0.0, true, 1_000_000);
    let r = go(d, scenario(200, 200, 200), 60_000);
    assert!(counter(&r, r#"crashes_total{box="worker"}"#) > 0);
    assert!(counter(&r, r#"redeliveries_total{box="q"}"#) > 0);
    assert_eq!(
        r.engine.model().stock_view(0).confirmed,
        counter(&r, r#"published_total{box="q"}"#)
    );
}
