mod common;

use common::{base_design, base_scenario, request, set};
use failcraft_schema::EngineKind;
use failcraft_sim_flashsale::{CAPABILITIES, Target, parse_and_validate};
use serde_json::{Value, json};

type Mutation = Box<dyn Fn(&mut Value, &mut Value)>;

fn ok_req() -> failcraft_schema::RunRequest {
    request(base_design(), base_scenario(), "000000000000002a", 60_000)
}

#[test]
fn accepts_base_design() {
    assert!(parse_and_validate(&ok_req()).is_ok());
}

#[test]
fn rejects_invalid_designs() {
    // (name, mutation, expected substring), applied to base_design()/base_scenario().
    let cases: Vec<(&str, Mutation, &str)> = vec![
        (
            "dup id",
            Box::new(|d, _| set(d, "/boxes/1/id", json!("buyers"))),
            "buyers: duplicate box id",
        ),
        (
            "dangling",
            Box::new(|d, _| set(d, "/links/0/to", json!("nope"))),
            "unknown box nope",
        ),
        (
            "bad role",
            Box::new(|d, _| set(d, "/links/2/role", json!("http"))),
            "checkout: http link to pg (postgres) not allowed",
        ),
        (
            "two buyers",
            Box::new(|d, _| {
                d["boxes"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"id":"b2","kind":"buyers"}))
            }),
            "expected exactly one buyers box, found 2",
        ),
        (
            "cycle",
            Box::new(|d, _| {
                d["boxes"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"id":"lb2","kind":"load_balancer","algorithm":"p2c"}));
                d["links"].as_array_mut().unwrap().extend([
                    json!({"from":"lb","to":"lb2","role":"http"}),
                    json!({"from":"lb2","to":"lb","role":"http"}),
                ]);
            }),
            "http links form a cycle",
        ),
        (
            "unreachable",
            Box::new(|d, _| {
                let mut co2 = d["boxes"][2].clone();
                co2["id"] = json!("co2");
                d["boxes"].as_array_mut().unwrap().push(co2);
                d["links"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"from":"co2","to":"pg","role":"stock_store"}));
            }),
            "co2: not reachable from buyers",
        ),
        (
            "lb depth",
            Box::new(|d, _| {
                for i in 2..=5 {
                    d["boxes"].as_array_mut().unwrap().push(json!({"id": format!("lb{i}"), "kind":"load_balancer","algorithm":"round_robin"}));
                }
                set(d, "/links/1/to", json!("lb2"));
                for (a, b) in [
                    ("lb2", "lb3"),
                    ("lb3", "lb4"),
                    ("lb4", "lb5"),
                    ("lb5", "checkout"),
                ] {
                    d["links"]
                        .as_array_mut()
                        .unwrap()
                        .push(json!({"from":a,"to":b,"role":"http"}));
                }
            }),
            "more than 4 load balancers in a chain",
        ),
        (
            "lb no target",
            Box::new(|d, _| {
                d["links"].as_array_mut().unwrap().remove(1);
            }),
            "lb: needs at least one http target",
        ),
        (
            "no store",
            Box::new(|d, _| {
                d["links"].as_array_mut().unwrap().remove(2);
            }),
            "checkout: needs exactly one stock_store link",
        ),
        (
            "zero replicas",
            Box::new(|d, _| set(d, "/boxes/2/replicas", json!(0))),
            "checkout: replicas must be > 0",
        ),
        (
            "fail_prob",
            Box::new(|d, _| set(d, "/boxes/4/fail_prob", json!(1.5))),
            "pay: fail_prob must be in [0, 1]",
        ),
        (
            "pool cap",
            Box::new(|d, _| {
                set(d, "/boxes/2/replicas", json!(1001));
                set(d, "/boxes/2/pool_size", json!(100));
            }),
            "100000",
        ),
        (
            "dc prob",
            Box::new(|_, s| set(s, "/buyers/double_click_prob", json!(-0.1))),
            "scenario: buyers.double_click_prob must be in [0, 1]",
        ),
        (
            "unique needs 1",
            Box::new(|_, s| set(s, "/skus/0/per_user_limit", json!(2))),
            "checkout: unique_constraint requires per_user_limit 1 on every sku",
        ),
        (
            "bad box id",
            Box::new(|d, _| set(d, "/boxes/1/id", json!("LB"))),
            "invalid params",
        ),
        (
            "unknown field",
            Box::new(|d, _| set(d, "/boxes/1/weight", json!(1))),
            "weight",
        ),
        (
            "engine flow",
            Box::new(|_, _| {}),
            "engine must be \"exact\"",
        ),
        // ruling P2a-27: u64 JSON fields stay <= 2^53-1
        (
            "stock cap",
            Box::new(|_, s| set(s, "/skus/0/stock", json!(1u64 << 53))),
            "sku-0 stock must be ≤ 9007199254740991",
        ),
        (
            "dist ns cap",
            Box::new(|d, _| set(d, "/boxes/2/app_time/ns", json!(1u64 << 53))),
            "checkout: app_time.ns must be ≤ 9007199254740991",
        ),
        (
            "sigma",
            Box::new(|d, _| {
                set(
                    d,
                    "/boxes/4/latency",
                    json!({"kind":"log_normal","median_ns":5,"sigma":-1.0}),
                )
            }),
            "pay: latency.sigma must be finite and ≥ 0",
        ),
        (
            "dup sku",
            Box::new(|_, s| {
                let k = s["skus"][0].clone();
                s["skus"].as_array_mut().unwrap().push(k);
            }),
            "scenario: duplicate sku id sku-0",
        ),
        (
            "backoff",
            Box::new(|d, _| set(d, "/boxes/2/retry/backoff/base_ms", json!(600))),
            "checkout: retry.backoff base_ms must be ≤ cap_ms",
        ),
        (
            "buyer backoff",
            Box::new(|_, s| set(s, "/buyers/retry/backoff/base_ms", json!(5000))),
            "scenario: buyers.retry.backoff base_ms must be ≤ cap_ms",
        ),
        (
            "pg zero conns",
            Box::new(|d, _| set(d, "/boxes/3/max_connections", json!(0))),
            "pg: max_connections must be > 0",
        ),
        (
            "no skus",
            Box::new(|_, s| set(s, "/skus", json!([]))),
            "scenario: skus must not be empty",
        ),
        (
            "two stores",
            Box::new(|d, _| {
                d["links"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"from":"checkout","to":"pg","role":"stock_store"}))
            }),
            "checkout: needs exactly one stock_store link",
        ),
        (
            "two payments",
            Box::new(|d, _| {
                d["links"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"from":"checkout","to":"pay","role":"payment_provider"}))
            }),
            "checkout: at most one payment_provider link",
        ),
        (
            "buyers no link",
            Box::new(|d, _| {
                d["links"].as_array_mut().unwrap().remove(0);
            }),
            "buyers: needs exactly one http link",
        ),
    ];
    for (name, f, needle) in cases {
        let (mut d, mut s) = (base_design(), base_scenario());
        f(&mut d, &mut s);
        let mut req = request(d, s, "000000000000002a", 60_000);
        if name == "engine flow" {
            req.engine = EngineKind::Flow;
        }
        let err = parse_and_validate(&req)
            .err()
            .unwrap_or_else(|| panic!("{name}: expected Err"));
        assert!(
            err.contains(needle),
            "{name}: {err:?} should contain {needle:?}"
        );
    }
}

#[test]
fn capability_matrix_lists_postgres_everything() {
    let pg = CAPABILITIES
        .iter()
        .find(|c| c.kind_name() == "postgres")
        .unwrap();
    assert_eq!(
        pg.strategies,
        [
            "naive_rmw",
            "select_for_update",
            "optimistic",
            "conditional_update"
        ]
    );
    assert_eq!(pg.isolations.len(), 3);
}

#[test]
fn buyer_cap_boundary() {
    let mut s = base_scenario();
    set(&mut s, "/buyers/count", json!(5_000_000));
    assert!(
        parse_and_validate(&request(
            base_design(),
            s.clone(),
            "000000000000002a",
            60_000
        ))
        .is_ok()
    );
    set(&mut s, "/buyers/count", json!(5_000_001));
    assert!(
        parse_and_validate(&request(base_design(), s, "000000000000002a", 60_000))
            .unwrap_err()
            .contains("5000000")
    );
}

#[test]
fn lb_targets_flatten_replicas_in_link_order() {
    let t = parse_and_validate(&request(
        base_design(),
        base_scenario(),
        "000000000000002a",
        1,
    ))
    .unwrap()
    .1;
    assert_eq!(
        t.lbs[0].targets,
        vec![
            Target::Replica {
                checkout: 0,
                replica: 0
            },
            Target::Replica {
                checkout: 0,
                replica: 1
            }
        ]
    );
    assert_eq!(t.front, Target::Lb(0));
}
