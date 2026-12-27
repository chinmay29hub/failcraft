mod common;

use common::{
    Run, gauge_at, k8s, push_box, push_link, request, run, scenario, set, tiny, with_deployment,
};
use serde_json::{Value, json};

fn scaled(max: u32, cpu_request: Option<u32>, app_init_ms: u64) -> Value {
    let mut design = tiny(json!({"kind": "conditional_update"}), "read_committed");
    set(&mut design, "/boxes/1/replicas", json!(2));
    set(&mut design, "/boxes/1/threads_per_replica", json!(2));
    set(
        &mut design,
        "/boxes/1/app_time",
        json!({"kind": "constant", "ns": 8_000_000}),
    );
    let mut design = with_deployment(design, cpu_request, (0, 0, app_init_ms));
    push_box(
        &mut design,
        json!({
            "id": "hpa", "kind": "autoscaler", "min_replicas": 2, "max_replicas": max,
            "metric": {"kind": "cpu", "target_pct": 70, "source": "resource"},
            "scale_down_window_ms": 300_000
        }),
    );
    push_link(&mut design, "hpa", "dep", "scales");
    design
}

fn overload(design: Value, ms: u64) -> Run {
    run(&request(
        design,
        scenario(40_000, 10_000_000, 60_000),
        "000000000000002a",
        ms,
    ))
}

#[test]
fn first_scale_up_at_first_sync() {
    let r = overload(scaled(20, Some(500), 5000), 60_000);
    let event = &k8s(&r).scale_events[0];
    assert_eq!((event.t_ns, event.from), (15_000_000_000, 2));
    assert!((3..=6).contains(&event.to), "{event:?}");
}

#[test]
fn every_scale_up_respects_rate_limit() {
    let r = overload(scaled(40, Some(500), 5000), 120_000);
    let summary = k8s(&r);
    let increases: Vec<_> = summary
        .scale_events
        .iter()
        .filter(|e| e.to > e.from)
        .collect();
    assert!(!increases.is_empty());
    for event in increases {
        assert!(
            event.to <= (2 * event.from).max(event.from + 4),
            "{event:?}"
        );
        assert_eq!(event.t_ns % 15_000_000_000, 0);
    }
}

#[test]
fn hpa_is_inert_without_cpu_request() {
    let r = overload(scaled(20, None, 5000), 60_000);
    assert!(k8s(&r).scale_events.is_empty());
    assert_eq!(gauge_at(&r, r#"hpa_inert{box="hpa"}"#, 59_000_000_000), 1.0);
}

#[test]
fn scale_down_waits_for_window() {
    let r = overload(scaled(20, Some(500), 5000), 420_000);
    let events = &k8s(&r).scale_events;
    let up_last = events
        .iter()
        .filter(|e| e.to > e.from)
        .map(|e| e.t_ns)
        .max()
        .unwrap();
    let down = events.iter().find(|e| e.to < e.from).expect("scales down");
    assert!(
        down.t_ns >= up_last + 300_000_000_000,
        "last increase at {up_last} ns, first decrease {down:?}"
    );
}

#[test]
fn starting_pods_dampen_next_scale_up() {
    let at_30 = |ms| {
        gauge_at(
            &overload(scaled(40, Some(500), ms), 45_000),
            r#"hpa_desired{box="hpa"}"#,
            30_000_000_001,
        )
    };
    let (slow, instant) = (at_30(60_000), at_30(0));
    assert!(slow <= instant, "{slow} vs {instant}");
}
