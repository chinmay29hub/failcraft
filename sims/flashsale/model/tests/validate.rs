mod common;

use common::{
    base_design, base_scenario, buyers, checkout_box, design, flow_request, pg_box, preset,
    request, scenario_file, set, testdata, try_build,
};
use failcraft_schema::{EngineKind, FlashSaleParams, Isolation};
use failcraft_sim_flashsale::{CAPABILITIES, Target, parse_and_validate, validate};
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
            "dup link",
            Box::new(|d, _| {
                d["links"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"from":"checkout","to":"pg","role":"stock_store"}))
            }),
            "link checkout->pg: duplicate stock_store link",
        ),
        (
            "two payments",
            Box::new(|d, _| {
                let mut pay2 = d["boxes"][4].clone();
                pay2["id"] = json!("pay2");
                d["boxes"].as_array_mut().unwrap().push(pay2);
                d["links"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"from":"checkout","to":"pay2","role":"payment_provider"}))
            }),
            "checkout: at most one payment_provider link",
        ),
        (
            "two stock stores (D2)",
            Box::new(|d, _| {
                let mut pg2 = d["boxes"][3].clone();
                pg2["id"] = json!("pg2");
                let mut co2 = d["boxes"][2].clone();
                co2["id"] = json!("co2");
                d["boxes"].as_array_mut().unwrap().extend([pg2, co2]);
                d["links"].as_array_mut().unwrap().extend([
                    json!({"from":"lb","to":"co2","role":"http"}),
                    json!({"from":"co2","to":"pg2","role":"stock_store"}),
                ]);
            }),
            "design: every stock_store link must reach the same store (found pg and pg2)",
        ),
        (
            "box cap",
            Box::new(|d, _| {
                for i in 0..252 {
                    d["boxes"].as_array_mut().unwrap().push(
                        json!({"id": format!("x{i}"), "kind":"load_balancer","algorithm":"p2c"}),
                    );
                }
            }),
            "design: at most 256 boxes",
        ),
        (
            "link cap",
            Box::new(|d, _| {
                let l = d["links"][0].clone();
                for _ in 0..1021 {
                    d["links"].as_array_mut().unwrap().push(l.clone());
                }
            }),
            "design: at most 1024 links",
        ),
        (
            "replica total",
            Box::new(|d, _| {
                set(d, "/boxes/2/replicas", json!(50_001));
                set(d, "/boxes/2/pool_size", json!(1));
                let mut co2 = d["boxes"][2].clone();
                co2["id"] = json!("co2");
                d["boxes"].as_array_mut().unwrap().push(co2);
                d["links"].as_array_mut().unwrap().extend([
                    json!({"from":"lb","to":"co2","role":"http"}),
                    json!({"from":"co2","to":"pg","role":"stock_store"}),
                ]);
            }),
            "design: total checkout replicas must be ≤ 100000",
        ),
        (
            "uniform order",
            Box::new(|d, _| {
                set(
                    d,
                    "/boxes/2/app_time",
                    json!({"kind":"uniform","min_ns":5,"max_ns":4}),
                )
            }),
            "checkout: app_time.min_ns must be ≤ max_ns",
        ),
        (
            "payment window",
            Box::new(|_, s| set(s, "/payment_window_ms", json!(0))),
            "scenario: payment_window_ms must be > 0",
        ),
        (
            "sku cap",
            Box::new(|_, s| {
                let skus = (0..65)
                    .map(|i| json!({"id": format!("s{i}"), "stock": 1, "per_user_limit": 1}))
                    .collect();
                s["skus"] = Value::Array(skus);
            }),
            "scenario: at most 64 skus",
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
        let req = request(d, s, "000000000000002a", 60_000);
        let err = parse_and_validate(&req)
            .err()
            .unwrap_or_else(|| panic!("{name}: expected Err"));
        assert!(
            err.contains(needle),
            "{name}: {err:?} should contain {needle:?}"
        );
    }
}

/// A1: a serde error names the box by id (`boxes[i]` without one, `links[i]` for a link) and
/// keeps the `invalid params:` prefix.
#[test]
fn serde_errors_name_the_box() {
    let cases: Vec<(&str, Mutation, [&str; 2])> = vec![
        (
            "unknown field",
            Box::new(|d, _| set(d, "/boxes/1/weight", json!(1))),
            ["invalid params: lb: ", "weight"],
        ),
        (
            "unknown strategy",
            Box::new(|d, _| set(d, "/boxes/3/strategy", json!({"kind":"bogus_strategy"}))),
            ["invalid params: pg: ", "bogus_strategy"],
        ),
        (
            "missing field",
            Box::new(|d, _| {
                d["boxes"][2].as_object_mut().unwrap().remove("pool_size");
            }),
            ["invalid params: checkout: ", "pool_size"],
        ),
        (
            "no id",
            Box::new(|d, _| {
                d["boxes"][4].as_object_mut().unwrap().remove("id");
            }),
            ["invalid params: boxes[4]: ", "id"],
        ),
        (
            "bad link role",
            Box::new(|d, _| set(d, "/links/1/role", json!("grpc"))),
            ["invalid params: links[1]: ", "grpc"],
        ),
    ];
    for (name, f, [prefix, detail]) in cases {
        let (mut d, mut s) = (base_design(), base_scenario());
        f(&mut d, &mut s);
        let err = parse_and_validate(&request(d, s, "000000000000002a", 60_000))
            .err()
            .unwrap_or_else(|| panic!("{name}: expected Err"));
        assert!(
            err.starts_with(prefix) && err.contains(detail),
            "{name}: {err:?} should start with {prefix:?} and name {detail:?}"
        );
    }
}

/// A3: every attempt keeps a slab slot, so buyers × (client attempts + a double click) is
/// capped at 20M.
#[test]
fn attempt_total_cap_boundary() {
    let mut s = base_scenario();
    set(&mut s, "/buyers/count", json!(4_000_000));
    set(&mut s, "/buyers/retry/max_attempts", json!(4));
    let req = |s: &Value| request(base_design(), s.clone(), "000000000000002a", 1);
    assert!(parse_and_validate(&req(&s)).is_ok());
    set(&mut s, "/buyers/count", json!(4_000_001));
    assert_eq!(
        parse_and_validate(&req(&s)).unwrap_err(),
        "scenario: buyers.count × (buyers.retry.max_attempts + 1) must be ≤ 20000000"
    );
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
            "conditional_update",
            "group_commit",
            "row_per_unit",
            "bucketed",
            "redis_lock",
            "advisory_lock"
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

fn flow_request_of(
    preset_id: &str,
    scenario: &str,
    duration_ms: u64,
) -> failcraft_schema::RunRequest {
    flow_request(preset(preset_id), scenario_file(scenario), duration_ms)
}

#[test]
fn exact_rejects_giant_with_flow_hint() {
    let mut req = flow_request_of("04-conditional-update", "double11-peak", 60_000);
    req.engine = EngineKind::Exact;
    assert!(
        parse_and_validate(&req)
            .unwrap_err()
            .contains("use the flow engine")
    );
    req.engine = EngineKind::Flow;
    assert!(parse_and_validate(&req).is_ok());
}

#[test]
fn flow_duration_cap_boundary() {
    let req = |ms| flow_request_of("04-conditional-update", "alibaba-2012-mini", ms);
    assert!(parse_and_validate(&req(20_000_000)).is_ok());
    assert_eq!(
        parse_and_validate(&req(20_000_001)).unwrap_err(),
        "duration_ms must be ≤ 20000000 for the flow engine"
    );
}

/// The giant scenarios and every `giant.json` case parse and validate for the flow engine
/// (their first consumer), and the attempts-total rule applies to exact only.
#[test]
fn giant_data_validates_on_flow() {
    for name in [
        "double11-peak",
        "double11-2012",
        "double11-waves",
        "xval-100k",
        "xval-1m",
    ] {
        let req = flow_request_of("04-conditional-update", name, 60_000);
        parse_and_validate(&req).unwrap_or_else(|e| panic!("{name}: {e}"));
    }
    for c in testdata("flashsale/giant.json")["cases"]
        .as_array()
        .unwrap()
    {
        let mut d = preset(c["preset"].as_str().unwrap());
        for (ptr, v) in c["design_patch"].as_object().unwrap() {
            set(&mut d, ptr, v.clone());
        }
        let ms = c["duration_ms"].as_u64().unwrap();
        let req = flow_request(d, scenario_file(c["scenario"].as_str().unwrap()), ms);
        parse_and_validate(&req).unwrap_or_else(|e| panic!("{}: {e}", c["id"]));
    }
}

#[test]
fn client_attempts_cap_boundary() {
    let mut s = base_scenario();
    set(&mut s, "/buyers/retry/max_attempts", json!(10));
    let req = |s: &Value| request(base_design(), s.clone(), "000000000000002a", 1);
    assert!(parse_and_validate(&req(&s)).is_ok());
    set(&mut s, "/buyers/retry/max_attempts", json!(11));
    assert_eq!(
        parse_and_validate(&req(&s)).unwrap_err(),
        "scenario: buyers.retry.max_attempts must be ≤ 10"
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

// ---- P2b (Task 3): kinds, roles, capabilities, graph rules, topology, presets ----

fn p2b_params(design: Value) -> FlashSaleParams {
    serde_json::from_value(json!({"design": design, "scenario": base_scenario()})).unwrap()
}

fn links(d: &mut Value) -> &mut Vec<Value> {
    d["links"].as_array_mut().unwrap()
}

fn drop_link(d: &mut Value, from: &str, to: &str) {
    links(d).retain(|l| !(l["from"] == from && l["to"] == to));
}

fn add_link(d: &mut Value, from: &str, to: &str, role: &str) {
    links(d).push(json!({"from": from, "to": to, "role": role}));
}

fn relink(d: &mut Value, from: &str, old_to: &str, new_to: &str) {
    for l in links(d) {
        if l["from"] == from && l["to"] == old_to {
            l["to"] = json!(new_to);
        }
    }
}

fn add_box(d: &mut Value, b: Value) {
    d["boxes"].as_array_mut().unwrap().push(b);
}

fn box_ix(d: &Value, id: &str) -> usize {
    d["boxes"]
        .as_array()
        .unwrap()
        .iter()
        .position(|b| b["id"] == id)
        .unwrap()
}

/// Copies box `id` and every link from it under `new_id`.
fn dup_box(d: &mut Value, id: &str, new_id: &str) {
    let mut b = d["boxes"][box_ix(d, id)].clone();
    b["id"] = json!(new_id);
    add_box(d, b);
    let copies: Vec<Value> = links(d)
        .iter()
        .filter(|l| l["from"] == id)
        .map(|l| {
            let mut l = l.clone();
            l["from"] = json!(new_id);
            l
        })
        .collect();
    links(d).extend(copies);
}

/// `box-defaults.json`'s config for `kind`, as box `id`.
fn default_box(kind: &str, id: &str) -> Value {
    let mut b = testdata("flashsale/box-defaults.json")[kind].clone();
    b["id"] = json!(id);
    b["kind"] = json!(kind);
    b
}

fn swap_to_mysql(d: &mut Value, id: &str) {
    let i = box_ix(d, id);
    d["boxes"][i] = default_box("mysql", id);
}

/// Box `bouncer` between checkout and pg: `checkout→bouncer order_store`, `bouncer→pg upstream`.
fn insert_pooler(d: &mut Value, flavor: &str) {
    let mut b = default_box("connection_pooler", "bouncer");
    b["flavor"] = json!(flavor);
    add_box(d, b);
    relink(d, "checkout", "pg", "bouncer");
    add_link(d, "bouncer", "pg", "upstream");
}

/// Preset 08 with `pg` as the stock store (strategy `s`): the stock_store links move from kv to
/// pg, and the reconciler (kv stock only) loses its kv link.
fn set_store_strategy_pg(d: &mut Value, s: Value) {
    set(d, "/boxes/4/strategy", s);
    for from in ["checkout", "worker", "expiry"] {
        relink(d, from, "kv", "pg");
    }
    drop_link(d, "recon", "kv");
}

fn swap_to_tidb_serializable(d: &mut Value) {
    let mut b = default_box("distributed_sql", "pg");
    b["flavor"] = json!({"kind": "tidb", "tso_time": {"kind": "constant", "ns": 500_000}});
    b["isolation"] = json!("serializable");
    let i = box_ix(d, "pg");
    d["boxes"][i] = b;
}

#[test]
fn p2b_presets_validate() {
    for p in [
        "05-group-commit",
        "06-row-per-unit",
        "07-bucketed",
        "08-redis-queue",
    ] {
        validate(&p2b_params(preset(p)), EngineKind::Exact).unwrap_or_else(|e| panic!("{p}: {e}"));
    }
}

#[test]
fn topology_resolves_preset_08() {
    let t = validate(&p2b_params(preset("08-redis-queue")), EngineKind::Exact).unwrap();
    let id = |s: usize| t.box_ids[t.stores[s].box_ix].as_str();
    assert_eq!((id(t.stock_store), id(t.order_store)), ("kv", "pg"));
    assert_eq!(t.checkouts[0].db.map(id), Some("pg"));
    assert_eq!(
        (t.workers.len(), t.relays.len(), t.reconcilers.len()),
        (1, 1, 1)
    );
    assert_eq!(id(t.relays[0].source), "pg");
    assert!(t.expiry.is_some() && t.faults.is_empty());
}

#[test]
fn box_defaults_cover_every_kind_and_swaps_validate() {
    let d = testdata("flashsale/box-defaults.json");
    let kinds: Vec<&str> = d.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(kinds.len(), 15);
    for kind in ["mysql", "distributed_sql", "nosql"] {
        let mut design = preset("04-conditional-update");
        let mut b = d[kind].clone();
        b["id"] = json!("pg");
        b["kind"] = json!(kind);
        set(&mut design, "/boxes/3", b);
        validate(&p2b_params(design), EngineKind::Exact).unwrap_or_else(|e| panic!("{kind}: {e}"));
    }
}

#[test]
fn rejects_invalid_p2b_designs() {
    // Ruling P2b-16: preset 08's queue is RabbitMQ, so "zero partitions" swaps in the Kafka
    // broker with partitions 0.
    let cases: Vec<(&str, Mutation, &str)> = vec![
        (
            "worker without queue",
            Box::new(|d, _| drop_link(d, "worker", "orders")),
            "worker: needs exactly one queue_consumer link",
        ),
        (
            "two stock stores",
            Box::new(|d, _| {
                add_box(
                    d,
                    json!({"id":"kv2","kind":"cache_kv","flavor":"valkey",
                "cmd_time":{"kind":"constant","ns":1},"script_time":{"kind":"constant","ns":1},"strategy":{"kind":"lua_reservation"}}),
                );
                relink(d, "worker", "kv", "kv2")
            }),
            "design: every stock_store link must reach the same store (found kv and kv2)",
        ),
        (
            "pgbouncer fronting mysql",
            Box::new(|d, _| {
                swap_to_mysql(d, "pg");
                insert_pooler(d, "pgbouncer")
            }),
            "bouncer: pgbouncer cannot front pg (mysql)",
        ),
        (
            "probes > buckets",
            Box::new(|d, _| {
                set(
                    d,
                    "/boxes/4/strategy",
                    json!({"kind":"bucketed","buckets":4,"probes":5}),
                )
            }),
            "pg: strategy.probes must be ≤ strategy.buckets",
        ),
        (
            "zero partitions",
            Box::new(|d, _| {
                set(
                    d,
                    "/boxes/6/broker",
                    json!({"kind":"kafka","partitions":0,"key":"order","rebalance":"consumer",
                        "rebalance_ms":3000,"commit":"after_process","consumer":"group"}),
                )
            }),
            "orders: broker.partitions must be > 0",
        ),
        (
            "direct + outbox",
            Box::new(|d, _| add_link(d, "checkout", "orders", "queue_producer")),
            "checkout: publishes directly and through outbox relay relay; pick one",
        ),
        (
            "failover on postgres",
            Box::new(|_, s| {
                s["faults"] =
                    json!([{"at_ms":1000,"target":"order_store","kind":{"kind":"failover"}}])
            }),
            "scenario: failover of pg (postgres) arrives in P2c",
        ),
        (
            "failover without replication",
            Box::new(|d, s| {
                set(d, "/boxes/3/replication", json!({"kind":"none"}));
                s["faults"] =
                    json!([{"at_ms":1000,"target":"stock_store","kind":{"kind":"failover"}}])
            }),
            "scenario: failover of kv needs replication async",
        ),
        (
            "memcached lua",
            Box::new(|d, _| set(d, "/boxes/3/flavor", json!("memcached"))),
            "kv: strategy lua_reservation not supported by memcached",
        ),
        (
            "redis_lock without backend",
            Box::new(|d, _| {
                set_store_strategy_pg(d, json!({"kind":"redis_lock","ttl_ms":100,"fencing":false}))
            }),
            "checkout: strategy redis_lock needs a lock_backend link",
        ),
        (
            "tidb serializable",
            Box::new(|d, _| swap_to_tidb_serializable(d)),
            "pg: isolation serializable not supported by tidb",
        ),
        (
            "two expiry boxes",
            Box::new(|d, _| dup_box(d, "expiry", "expiry2")),
            "design: at most one reservation_expiry box",
        ),
    ];
    for (name, mutate, want) in cases {
        let (mut d, mut s) = (preset("08-redis-queue"), base_scenario());
        mutate(&mut d, &mut s);
        let p: FlashSaleParams =
            serde_json::from_value(json!({"design": d, "scenario": s})).unwrap();
        let e = validate(&p, EngineKind::Exact)
            .err()
            .unwrap_or_else(|| panic!("{name}: accepted"));
        assert!(e.contains(want), "{name}: {e}");
    }
}

#[test]
fn capability_rows_match_the_matrix() {
    let row = |k: &str, f: Option<&str>| {
        CAPABILITIES
            .iter()
            .find(|c| c.kind_name() == k && c.flavor_name() == f)
            .unwrap()
    };
    assert!(row("postgres", None).strategies.contains(&"advisory_lock"));
    assert!(!row("mysql", None).strategies.contains(&"advisory_lock"));
    assert_eq!(row("cache_kv", Some("memcached")).strategies, &["kv_decr"]);
    assert!(
        !row("distributed_sql", Some("tidb"))
            .isolations
            .contains(&Isolation::Serializable)
    );
    assert!(
        CAPABILITIES
            .iter()
            .all(|c| c.source.starts_with("https://"))
    );
}

#[test]
fn every_p2b_preset_builds() {
    for p in [
        "05-group-commit",
        "06-row-per-unit",
        "07-bucketed",
        "08-redis-queue",
    ] {
        let e = try_build(&request(
            preset(p),
            base_scenario(),
            "000000000000002a",
            1000,
        ));
        assert!(e.is_ok(), "{p}: {:?}", e.err());
    }
}

/// Task 14 lifts the Task 13 gate: a `cache_kv` stock store builds.
#[test]
fn kv_stock_store_builds() {
    let kv = json!({"id": "kv", "kind": "cache_kv", "flavor": "valkey",
        "cmd_time": {"kind": "constant", "ns": 20000},
        "script_time": {"kind": "constant", "ns": 50000},
        "strategy": {"kind": "lua_reservation"}});
    let d = design(
        vec![
            buyers(),
            checkout_box("checkout"),
            kv,
            pg_box(
                "db",
                json!({"kind": "conditional_update"}),
                "read_committed",
            ),
        ],
        &[
            ("buyers", "checkout", "http"),
            ("checkout", "kv", "stock_store"),
            ("checkout", "db", "order_store"),
        ],
    );
    try_build(&request(d, base_scenario(), "000000000000002a", 1000))
        .unwrap_or_else(|e| panic!("{e}"));
}
