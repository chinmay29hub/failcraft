//! Degenerate / hostile inputs: every case must either fail validation with a message that
//! names the offending field, or finish (exact and flow) without panic, hang or nondeterminism.
mod common;

use std::sync::mpsc;
use std::time::Duration;

use common::{base_design, base_scenario, flow_request, request, set};
use failcraft_engine_core::{Engine, EngineOptions, Model, StepOutcome};
use failcraft_schema::RunRequest;
use failcraft_sim_flashsale::{build, build_flow};
use serde_json::{Value, json};

/// Runs to the end; returns (events, hash-ish fingerprint of summary+counters).
fn drive<M: Model>(mut e: Engine<M>) -> String {
    let mut counters = std::collections::BTreeMap::<String, u64>::new();
    loop {
        let out = e.step(100_000);
        for b in e.take_buckets() {
            for (k, v) in b.counters {
                *counters.entry(k).or_default() += v;
            }
        }
        if matches!(out, StepOutcome::Finished { .. }) {
            break;
        }
    }
    format!("{:?}|{:?}", e.summary(), counters)
}

fn exec(req: &RunRequest) -> Result<String, String> {
    let opts = EngineOptions::from_request(req)?;
    if req.engine == failcraft_schema::EngineKind::Flow {
        Ok(drive(build_flow(req, opts, "t")?))
    } else {
        Ok(drive(build(req, opts, "t")?))
    }
}

/// Runs on a thread with a timeout; panics and hangs both fail the test.
fn attempt(req: RunRequest, what: &str) -> Result<String, String> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let r = std::panic::catch_unwind(|| exec(&req));
        let _ = tx.send(r);
    });
    match rx.recv_timeout(Duration::from_secs(60)) {
        Ok(Ok(r)) => r,
        Ok(Err(_)) => panic!("{what}: PANIC"),
        Err(_) => panic!("{what}: HANG (>60s)"),
    }
}

fn both(d: &Value, s: &Value, seed: &str, ms: u64, what: &str) -> [Result<String, String>; 2] {
    let ex = request(d.clone(), s.clone(), seed, ms);
    let mut fl = flow_request(d.clone(), s.clone(), ms);
    fl.seed = ex.seed;
    let a = attempt(ex.clone(), what);
    let b = attempt(fl.clone(), what);
    // determinism: a second run is bit-identical
    assert_eq!(a, attempt(ex, what), "{what}: exact nondeterministic");
    assert_eq!(b, attempt(fl, what), "{what}: flow nondeterministic");
    [a, b]
}

fn small() -> (Value, Value) {
    let d = base_design();
    let mut s = base_scenario();
    set(&mut s, "/buyers/count", json!(200));
    (d, s)
}

#[test]
fn must_finish_cases() {
    // (name, mutation) - all valid-but-degenerate: must run on both engines.
    type M = Box<dyn Fn(&mut Value, &mut Value)>;
    let cases: Vec<(&str, M)> = vec![
        (
            "zero stock",
            Box::new(|_, s| set(s, "/skus/0/stock", json!(0))),
        ),
        (
            "one stock",
            Box::new(|_, s| set(s, "/skus/0/stock", json!(1))),
        ),
        (
            "one buyer",
            Box::new(|_, s| set(s, "/buyers/count", json!(1))),
        ),
        (
            "huge stock",
            Box::new(|_, s| set(s, "/skus/0/stock", json!(u32::MAX as u64 * 4))),
        ),
        (
            "fault at 0",
            Box::new(
                |_, s| s["faults"] = json!([{"at_ms":0,"target":"stock_store","kind":{"kind":"down","duration_ms":500}}]),
            ),
        ),
        (
            "fault after end",
            Box::new(
                |_, s| s["faults"] = json!([{"at_ms":80_000_000u64,"target":"stock_store","kind":{"kind":"down","duration_ms":500}}]),
            ),
        ),
        (
            "cross-role faults",
            Box::new(|_, s| {
                s["faults"] = json!([
                    {"at_ms":100,"target":"stock_store","kind":{"kind":"down","duration_ms":800}},
                    {"at_ms":300,"target":"payment_provider","kind":{"kind":"latency","duration_ms":500,"latency_ms":9999,"jitter_ms":9999}},
                    {"at_ms":900,"target":"stock_store","kind":{"kind":"pause","duration_ms":100}}
                ])
            }),
        ),
        (
            "all down",
            Box::new(|_, s| {
                s["faults"] = json!([
                    {"at_ms":0,"target":"stock_store","kind":{"kind":"down","duration_ms":60000}},
                    {"at_ms":0,"target":"payment_provider","kind":{"kind":"down","duration_ms":60000}}
                ])
            }),
        ),
        (
            "zero latency",
            Box::new(|d, _| set(d, "/boxes/3/stmt_time", json!({"kind":"constant","ns":0}))),
        ),
        (
            "zero app time",
            Box::new(|d, _| set(d, "/boxes/2/app_time", json!({"kind":"constant","ns":0}))),
        ),
        (
            "fail_prob 1",
            Box::new(|d, _| set(d, "/boxes/4/fail_prob", json!(1.0))),
        ),
        (
            "fail_prob 0",
            Box::new(|d, _| set(d, "/boxes/4/fail_prob", json!(0.0))),
        ),
        (
            "double click 1",
            Box::new(|_, s| set(s, "/buyers/double_click_prob", json!(1.0))),
        ),
        (
            "pool 1 thread 1",
            Box::new(|d, _| {
                set(d, "/boxes/2/pool_size", json!(1));
                set(d, "/boxes/2/threads_per_replica", json!(1));
                set(d, "/boxes/2/replicas", json!(1));
            }),
        ),
    ];
    for (name, m) in cases {
        for seed in ["0000000000000000", "ffffffffffffffff", "000000000000002a"] {
            let (mut d, mut s) = small();
            m(&mut d, &mut s);
            for (i, r) in both(&d, &s, seed, 20_000, name).iter().enumerate() {
                if let Err(e) = r {
                    panic!("{name} seed {seed} engine {i}: expected to run, got: {e}");
                }
            }
        }
    }
}

#[test]
fn zero_duration_and_huge_buyers() {
    let (d, s) = small();
    for r in both(&d, &s, "000000000000002a", 0, "duration 0") {
        // either a clear error or a run; just never a panic/hang (checked in attempt)
        if let Err(e) = r {
            assert!(e.contains("duration"), "{e}");
        }
    }
    let (d, mut s) = small();
    set(&mut s, "/buyers/count", json!(4_000_000));
    set(&mut s, "/buyers/retry/max_attempts", json!(1));
    let r = attempt(flow_request(d, s, 10_000), "4M buyers flow");
    assert!(r.is_ok(), "{r:?}");
}

#[test]
fn must_reject_cases_name_the_field() {
    // (name, mutation, substring the message must contain)
    type M = Box<dyn Fn(&mut Value, &mut Value)>;
    let cases: Vec<(&str, M, &str)> = vec![
        (
            "neg prob",
            Box::new(|d, _| set(d, "/boxes/4/fail_prob", json!(-0.1))),
            "fail_prob",
        ),
        (
            "prob > 1",
            Box::new(|d, _| set(d, "/boxes/4/fail_prob", json!(1.5))),
            "fail_prob",
        ),
        (
            "dc prob > 1",
            Box::new(|_, s| set(s, "/buyers/double_click_prob", json!(2.0))),
            "double_click_prob",
        ),
        (
            "neg stock",
            Box::new(|_, s| set(s, "/skus/0/stock", json!(-1))),
            "stock",
        ),
        (
            "neg count",
            Box::new(|_, s| set(s, "/buyers/count", json!(-5))),
            "count",
        ),
        (
            "nan-ish null",
            Box::new(|d, _| set(d, "/boxes/4/fail_prob", Value::Null)),
            "fail_prob",
        ),
        (
            "string number",
            Box::new(|d, _| set(d, "/boxes/2/replicas", json!("many"))),
            "replicas",
        ),
        (
            "zero replicas",
            Box::new(|d, _| set(d, "/boxes/2/replicas", json!(0))),
            "replicas",
        ),
        (
            "zero threads",
            Box::new(|d, _| set(d, "/boxes/2/threads_per_replica", json!(0))),
            "threads",
        ),
        (
            "zero pool",
            Box::new(|d, _| set(d, "/boxes/2/pool_size", json!(0))),
            "pool",
        ),
        (
            "zero cores",
            Box::new(|d, _| set(d, "/boxes/3/cpu_cores", json!(0))),
            "cpu_cores",
        ),
        (
            "empty boxes",
            Box::new(|d, _| set(d, "/boxes", json!([]))),
            "buyers",
        ),
        (
            "no links",
            Box::new(|d, _| set(d, "/links", json!([]))),
            "http link",
        ),
        (
            "self link",
            Box::new(|d, _| {
                d["links"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"from":"lb","to":"lb","role":"http"}))
            }),
            "lb",
        ),
        (
            "dup link",
            Box::new(|d, _| {
                let l = d["links"][0].clone();
                d["links"].as_array_mut().unwrap().push(l);
            }),
            "buyers",
        ),
        (
            "empty id",
            Box::new(|d, _| set(d, "/boxes/1/id", json!(""))),
            "id",
        ),
        (
            "unknown fault target",
            Box::new(|_, s| {
                s["faults"] = json!([{"at_ms":1,"target":"nope","kind":{"kind":"failover"}}])
            }),
            "target",
        ),
        (
            "fault no payment",
            Box::new(|d, s| {
                drop_pay(d);
                s["faults"] = json!([{"at_ms":1,"target":"payment_provider","kind":{"kind":"down","duration_ms":5}}])
            }),
            "payment",
        ),
        (
            "zero buyers",
            Box::new(|_, s| set(s, "/buyers/count", json!(0))),
            "buyers.count",
        ),
        (
            "zero attempts",
            Box::new(|_, s| set(s, "/buyers/retry/max_attempts", json!(0))),
            "max_attempts",
        ),
        (
            "zero timeout",
            Box::new(|_, s| set(s, "/buyers/timeout_ms", json!(0))),
            "timeout_ms",
        ),
        (
            "fault zero duration",
            Box::new(
                |_, s| s["faults"] = json!([{"at_ms":100,"target":"stock_store","kind":{"kind":"down","duration_ms":0}}]),
            ),
            "duration_ms",
        ),
        (
            "fault huge duration",
            Box::new(
                |_, s| s["faults"] = json!([{"at_ms":100,"target":"stock_store","kind":{"kind":"pause","duration_ms":u32::MAX}}]),
            ),
            "duration_ms",
        ),
        (
            "fault at_ms overflow",
            Box::new(
                |_, s| s["faults"] = json!([{"at_ms":u32::MAX,"target":"stock_store","kind":{"kind":"down","duration_ms":5}}]),
            ),
            "at_ms",
        ),
        (
            "overlapping faults",
            Box::new(|_, s| {
                s["faults"] = json!([
                    {"at_ms":100,"target":"stock_store","kind":{"kind":"down","duration_ms":800}},
                    {"at_ms":300,"target":"stock_store","kind":{"kind":"pause","duration_ms":800}}
                ])
            }),
            "overlaps",
        ),
        (
            "zero window",
            Box::new(|_, s| set(s, "/buyers/arrival/window_ms", json!(0))),
            "window_ms",
        ),
        (
            "empty skus",
            Box::new(|_, s| set(s, "/skus", json!([]))),
            "skus",
        ),
        (
            "dup sku",
            Box::new(|_, s| {
                let k = s["skus"][0].clone();
                s["skus"].as_array_mut().unwrap().push(k);
            }),
            "sku",
        ),
        (
            "unknown field",
            Box::new(|d, _| set(d, "/boxes/2/bogus", json!(1))),
            "bogus",
        ),
    ];
    for (name, m, want) in cases {
        let (mut d, mut s) = small();
        m(&mut d, &mut s);
        for req in [
            request(d.clone(), s.clone(), "000000000000002a", 5000),
            flow_request(d.clone(), s.clone(), 5000),
        ] {
            let e = attempt(req, name).expect_err(name);
            assert!(
                !e.is_empty() && e.to_lowercase().contains(want),
                "{name}: {e:?} lacks {want:?}"
            );
        }
    }
}

fn drop_pay(d: &mut Value) {
    common::drop_box(d, "pay");
}

#[test]
fn exact_and_flow_agree_on_validity() {
    let (d, s) = small();
    let e = request(d.clone(), s.clone(), "000000000000002a", 3000);
    let f = flow_request(d, s, 3000);
    assert_eq!(attempt(e, "e").is_ok(), attempt(f, "f").is_ok());
}

/// Seeded mutation fuzz: random numeric leaves of every preset set to hostile values. Any
/// outcome but a panic / hang / empty error / nondeterminism is fine.
#[test]
fn mutation_fuzz_presets() {
    const SCENARIOS: [&str; 6] = [
        "alibaba-2012-faults",
        "redis-failover",
        "undersell-demo",
        "reservation-ttl-demo",
        "snkrs-draw-mini",
        "k8s-flash-spike",
    ];
    const EDGE: [i64; 8] = [0, 1, 2, -1, 3, 1000, u32::MAX as i64, i64::MAX];
    fn numeric_leaves(v: &Value, p: String, out: &mut Vec<String>) {
        match v {
            Value::Object(m) => m
                .iter()
                .for_each(|(k, c)| numeric_leaves(c, format!("{p}/{k}"), out)),
            Value::Array(a) => a
                .iter()
                .enumerate()
                .for_each(|(i, c)| numeric_leaves(c, format!("{p}/{i}"), out)),
            Value::Number(_) | Value::Bool(_) => out.push(p),
            _ => {}
        }
    }
    let mut x = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    let mut names: Vec<String> = std::fs::read_dir(format!(
        "{}/../../../testdata/flashsale/presets",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
    .filter_map(|e| {
        e.ok()?
            .file_name()
            .to_str()?
            .strip_suffix(".json")
            .map(str::to_owned)
    })
    .collect();
    names.sort();
    for name in names {
        let base = common::preset(&name);
        let mut leaves = Vec::new();
        numeric_leaves(&base, String::new(), &mut leaves);
        for round in 0..6 {
            let mut d = base.clone();
            let mut muts = String::new();
            for _ in 0..1 + round % 3 {
                let ptr = &leaves[(next() % leaves.len() as u64) as usize];
                let v = EDGE[(next() % EDGE.len() as u64) as usize];
                let nv = if next() % 4 == 0 {
                    json!(v as f64 / 3.0)
                } else {
                    json!(v)
                };
                muts += &format!(" {ptr}={nv}");
                *d.pointer_mut(ptr).unwrap() = nv;
            }
            let mut s = base_scenario();
            set(&mut s, "/buyers/count", json!(300));
            let tag = format!("{name} round {round}{muts}");
            // scenario fuzz: same hostile values over a scenario file (faults, bots, skus)
            let sc = common::scenario_file(SCENARIOS[round % SCENARIOS.len()]);
            let mut sleaves = Vec::new();
            numeric_leaves(&sc, String::new(), &mut sleaves);
            let mut s2 = sc.clone();
            set(&mut s2, "/buyers/count", json!(300));
            let ptr = &sleaves[(next() % sleaves.len() as u64) as usize];
            let sv = EDGE[(next() % EDGE.len() as u64) as usize];
            *s2.pointer_mut(ptr).unwrap() = json!(sv);
            let stag = format!(
                "{tag} scenario {} {ptr}={sv}",
                SCENARIOS[round % SCENARIOS.len()]
            );
            if s2["buyers"]["count"].as_u64().is_some_and(|c| c > 5000) {
                continue;
            }
            for r in both(&base, &s2, "0000000000000000", 3000, &stag) {
                if let Err(e) = r {
                    assert!(e.len() > 8, "{tag}: uninformative error {e:?}");
                }
            }
            for r in both(&d, &s, "ffffffffffffffff", 3000, &tag) {
                if let Err(e) = r {
                    assert!(e.len() > 8, "{tag}: uninformative error {e:?}");
                }
            }
        }
    }
}

#[test]
fn run_options_extremes() {
    let (d, s) = small();
    for (bucket_ms, max_events, duration_ms) in [
        (0, 1000, 1000),
        (100, 0, 1000),
        (u32::MAX, 1000, 1000),
        (1, 1, 1000),
        (100, 1000, 0),
        (100, 1000, u64::MAX),
    ] {
        for flow in [false, true] {
            let mut req = request(d.clone(), s.clone(), "ffffffffffffffff", duration_ms);
            if flow {
                req.engine = failcraft_schema::EngineKind::Flow;
            }
            req.options.bucket_ms = bucket_ms;
            req.options.max_events = max_events;
            let tag =
                format!("bucket {bucket_ms} events {max_events} dur {duration_ms} flow {flow}");
            // a clear error or a (possibly truncated) run; never panic / hang
            if let Err(e) = attempt(req, &tag) {
                assert!(e.len() > 8, "{tag}: {e:?}");
            }
        }
    }
}
