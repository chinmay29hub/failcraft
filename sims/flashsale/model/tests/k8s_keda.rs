mod common;

use common::{
    async_design, go, k8s, kafka, push_box, push_link, scenario, set_box, with_deployment,
};
use serde_json::{Value, json};

fn worker_autoscaler(broker: Value, allow_idle: bool, min: u32, max: u32) -> Value {
    let mut design = with_deployment(async_design(broker), Some(500), (0, 0, 0));
    design["links"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|l| l["from"] == "dep")
        .unwrap()["to"] = json!("worker");
    push_box(
        &mut design,
        json!({
            "id": "keda", "kind": "autoscaler", "min_replicas": min, "max_replicas": max,
            "metric": {
                "kind": "queue_lag", "lag_threshold": 10, "activation_lag_threshold": 0,
                "cooldown_ms": 300000, "polling_interval_ms": 30000, "allow_idle_consumers": allow_idle
            },
            "scale_down_window_ms": 0
        }),
    );
    push_link(&mut design, "keda", "dep", "scales");
    design
}

fn kafka_group() -> Value {
    kafka(4, "order", "consumer", "after_process", "group")
}

#[test]
fn scales_from_zero_on_first_poll_and_drains() {
    let r = go(
        worker_autoscaler(kafka_group(), false, 0, 4),
        scenario(10, 100, 500),
        60_000,
    );
    let k = k8s(&r);
    let e = &k.scale_events[0];
    assert_eq!((e.t_ns, e.from, e.to), (30_000_000_000, 0, 1));
    let q = r.engine.model().queue_view(0);
    assert_eq!((q.ready, q.inflight), (0, 0));
    assert_eq!(r.engine.model().stock_view(0).orders_created, 10);
}

#[test]
fn replicas_capped_at_kafka_partitions_unless_idle_consumers_allowed() {
    let high = |allow_idle| {
        let mut design = worker_autoscaler(kafka_group(), allow_idle, 0, 8);
        set_box(
            &mut design,
            "worker",
            "/process_time",
            json!({"kind":"constant","ns":2_000_000_000u64}),
        );
        let r = go(design, scenario(1000, 5000, 5000), 90_000);
        k8s(&r).scale_events.iter().map(|e| e.to).max().unwrap()
    };
    assert_eq!(high(false), 4);
    assert_eq!(high(true), 8);
}

#[test]
fn scales_to_zero_after_cooldown() {
    let r = go(
        worker_autoscaler(kafka_group(), false, 0, 4),
        scenario(10, 100, 500),
        400_000,
    );
    let k = k8s(&r);
    let e = k
        .scale_events
        .iter()
        .find(|e| e.to == 0)
        .expect("no scale to zero");
    assert_eq!(e.t_ns, 360_000_000_000);
    assert_eq!(k.deployments[0].final_ready, 0);
}

#[test]
fn cpu_autoscaler_can_manage_a_worker_deployment() {
    let mut d = worker_autoscaler(common::rabbit(10, 5, true, 100_000), false, 2, 8);
    set_box(
        &mut d,
        "keda",
        "/metric",
        json!({"kind": "cpu", "target_pct": 70, "source": "container_resource"}),
    );
    set_box(
        &mut d,
        "worker",
        "/process_time",
        json!({"kind":"constant","ns":1_000_000_000u64}),
    );
    let r = go(d, scenario(1000, 5000, 5000), 45_000);
    assert!(k8s(&r).scale_events.iter().any(|e| e.to > 2));
}

#[test]
fn queue_lag_is_rejected_for_a_checkout_deployment() {
    let mut d = worker_autoscaler(kafka_group(), false, 0, 4);
    d["links"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|l| l["from"] == "dep")
        .unwrap()["to"] = json!("checkout");
    let req = common::request(d, scenario(10, 100, 500), "000000000000002a", 60_000);
    assert_eq!(
        common::try_build(&req).err().unwrap(),
        "keda: queue_lag needs a deployment that manages a worker"
    );
}
