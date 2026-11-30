//! Token frames (`DynRunner::take_frames`): they never change results, are deterministic,
//! time-ordered, name design boxes and sample large populations.

use std::collections::BTreeMap;

use failcraft_registry::create_runner;
use failcraft_schema::{RunSummary, RunUpdate};
use serde_json::Value;

/// The request of the first golden case for sim `id`, across `testdata/goldens/*.json` (the same
/// lookup as `golden_request` in `registry/src/lib.rs`).
fn golden_request(id: &str) -> Value {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../testdata/goldens");
    let mut paths: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    paths.sort();
    for p in paths {
        let file: Value = serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap();
        if let Some(c) = file["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["request"]["sim"] == id)
        {
            return c["request"].clone();
        }
    }
    panic!("{id}: no golden case");
}

fn flash_request() -> Value {
    let mut req = golden_request("flashsale");
    req["duration_ms"] = 2_000.into();
    req
}

/// Runs `req` to the end; with `frames`, takes every step's frames buffer (empty ones kept).
fn run(req: &Value, frames: bool) -> (RunSummary, Vec<Vec<u8>>) {
    let mut r = create_runner(&req.to_string()).unwrap();
    let (mut summary, mut buffers) = (None, Vec::new());
    while !r.is_done() {
        for u in r.step_updates(100_000) {
            if let RunUpdate::Done { summary: s } = u {
                summary = Some(s);
            }
        }
        if frames {
            buffers.push(r.take_frames());
        }
    }
    (summary.expect("run ends with a done update"), buffers)
}

struct Frame {
    weight: u32,
    t_ns: Vec<f64>,
    token: Vec<u32>,
    box_ix: Vec<u16>,
    status: Vec<u8>,
}

fn decode(b: &[u8]) -> Frame {
    let u32_at = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
    assert_eq!(&b[0..4], b"FCT1");
    let n = u32_at(4) as usize;
    assert_eq!(u32_at(12), 0);
    assert_eq!(b.len(), 16 + 15 * n);
    Frame {
        weight: u32_at(8),
        t_ns: (0..n)
            .map(|i| f64::from_le_bytes(b[16 + 8 * i..24 + 8 * i].try_into().unwrap()))
            .collect(),
        token: (0..n).map(|i| u32_at(16 + 8 * n + 4 * i)).collect(),
        box_ix: (0..n)
            .map(|i| u16::from_le_bytes([b[16 + 12 * n + 2 * i], b[17 + 12 * n + 2 * i]]))
            .collect(),
        status: b[16 + 14 * n..].to_vec(),
    }
}

#[test]
fn frames_do_not_change_results() {
    let req = flash_request();
    let (with, buffers) = run(&req, true);
    let (without, _) = run(&req, false);
    assert!(buffers.iter().any(|b| !b.is_empty()));
    assert_eq!(with.result_hash, without.result_hash);
    assert_eq!(with.output_hash, without.output_hash);
    assert_eq!(with.events_processed, without.events_processed);
    assert_eq!(with.sim_summary, without.sim_summary);
}

#[test]
fn frames_are_deterministic() {
    let req = flash_request();
    let a = run(&req, true).1.concat();
    let b = run(&req, true).1.concat();
    assert!(!a.is_empty());
    assert_eq!(a, b);
}

#[test]
fn frames_are_time_ordered_and_name_design_boxes() {
    let req = flash_request();
    let boxes = req["params"]["design"]["boxes"].as_array().unwrap().len();
    let mut last = 0.0;
    let mut saw_ok = false;
    for b in run(&req, true).1.iter().filter(|b| !b.is_empty()) {
        let f = decode(b);
        assert_eq!(f.weight, 1);
        for t in &f.t_ns {
            assert!(*t >= last, "{t} after {last}");
            last = *t;
        }
        assert!(f.box_ix.iter().all(|&x| usize::from(x) < boxes));
        assert!(f.status.iter().all(|&s| s <= 3));
        saw_ok |= f.status.contains(&1);
    }
    assert!(last > 0.0);
    assert!(saw_ok, "no Ok response recorded");
}

#[test]
fn each_token_has_at_most_one_final_record() {
    // A late answer to an attempt the client already timed out records nothing (ruling P3b-4).
    // A 20 ms client timeout: most attempts time out while the server keeps working.
    let mut req = flash_request();
    req["params"]["scenario"]["buyers"]["timeout_ms"] = 20.into();
    let mut finals: BTreeMap<u32, u32> = BTreeMap::new();
    for b in run(&req, true).1.iter().filter(|b| !b.is_empty()) {
        let f = decode(b);
        for (tok, s) in f.token.iter().zip(&f.status) {
            if *s != 0 {
                *finals.entry(*tok).or_default() += 1;
            }
        }
    }
    assert!(!finals.is_empty());
    assert!(
        finals.values().all(|&n| n == 1),
        "a token has two final records"
    );
}

#[test]
fn large_populations_are_sampled() {
    let mut req = golden_request("flashsale");
    req["duration_ms"] = 200.into();
    req["params"]["scenario"]["buyers"]["count"] = 20_000.into();
    let buffers: Vec<_> = run(&req, true)
        .1
        .into_iter()
        .filter(|b| !b.is_empty())
        .collect();
    assert!(!buffers.is_empty());
    assert!(buffers.iter().all(|b| decode(b).weight == 4));
}

#[test]
fn toy_sim_has_no_frames() {
    let (_, buffers) = run(&golden_request("toy.single-queue"), true);
    assert!(!buffers.is_empty());
    assert!(buffers.iter().all(Vec::is_empty));
}
