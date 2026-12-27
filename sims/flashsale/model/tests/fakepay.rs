//! Replays `testdata/conformance/fakepay.json` (the P6a format) against the model's provider.

mod common;

use std::collections::BTreeMap;

use common::testdata;
use failcraft_schema::Dist;
use failcraft_sim_flashsale::fakepay::{
    Completion, PayReq, PayStatus, Probs, Provider, Reply, Start, conformance_draws,
};
use serde_json::Value;

fn seed_of(v: &Value) -> u64 {
    u64::from_str_radix(v.as_str().unwrap(), 16).unwrap()
}

fn status_name(s: PayStatus) -> &'static str {
    match s {
        PayStatus::Captured => "captured",
        PayStatus::Declined => "declined",
        PayStatus::Failed => "failed",
        PayStatus::Pending => "pending",
        PayStatus::Authorized => "authorized",
        PayStatus::Voided => "voided",
        PayStatus::Refunded => "refunded",
    }
}

fn wire(code: u16, error: &'static str) -> Completion {
    Completion::Reply(Reply {
        code,
        status: None,
        error: Some(error),
        id: 0,
    })
}

struct Harness {
    pv: Provider,
    config: Value,
    seed: u64,
    keys: BTreeMap<String, u32>,
}

impl Harness {
    fn start(&mut self, key: &str, order: u64, amount: u64) -> (u32, Start) {
        let id = match self.keys.get(key) {
            Some(&id) => id,
            None => {
                let id = self.keys.len() as u32;
                self.keys.insert(key.to_owned(), id);
                id
            }
        };
        let req = PayReq {
            order,
            buyer: 0,
            amount,
        };
        (id, self.pv.start(id, req))
    }

    fn complete(&mut self, id: u32, key: &str) -> Completion {
        let c = &self.config;
        let latency: Dist = serde_json::from_value(c["latency"].clone()).unwrap();
        let p = |f: &str| c[f].as_f64().unwrap();
        let probs = Probs {
            error: p("error_prob"),
            decline: p("fail_prob"),
            unknown: p("unknown_outcome_prob"),
            pending: 0.0,
            manual: false,
        };
        let (_ns, draws) = conformance_draws(self.seed, key, &latency);
        self.pv.complete(id, draws, probs)
    }

    fn pay(&mut self, step: &Value) -> Completion {
        let key = step["key"].as_str().unwrap();
        let (id, start) = self.start(
            key,
            step["order"].as_u64().unwrap(),
            step["amount"].as_u64().unwrap(),
        );
        match start {
            Start::New => self.complete(id, key),
            Start::Replay(r) => Completion::Reply(r),
            Start::Conflict => wire(409, "concurrent_request"),
            Start::Reuse => wire(400, "idempotency_key_reuse"),
        }
    }
}

fn replay_case(case: &Value) {
    let name = case["name"].as_str().unwrap();
    let mut h = Harness {
        pv: Provider::new(),
        config: case["config"].clone(),
        seed: seed_of(&case["seed"]),
        keys: BTreeMap::new(),
    };
    let mut outcomes: Vec<Option<Completion>> = Vec::new();
    for (i, step) in case["steps"].as_array().unwrap().iter().enumerate() {
        let at = format!("{name} step {i}");
        let expect = &step["expect"];
        let mut outcome = None;
        match step["op"].as_str().unwrap() {
            "pay" => {
                let got = h.pay(step);
                match got {
                    Completion::NoResponse => {
                        assert_eq!(expect["no_response"], true, "{at}: unexpected no_response");
                    }
                    Completion::Reply(r) => {
                        assert!(
                            expect["no_response"].is_null(),
                            "{at}: expected no_response"
                        );
                        assert_eq!(
                            u64::from(r.code),
                            expect["status"].as_u64().unwrap(),
                            "{at}: code"
                        );
                        if let Some(want) = expect["payment_status"].as_str() {
                            assert_eq!(
                                r.status.map(status_name),
                                Some(want),
                                "{at}: payment_status"
                            );
                        }
                        if let Some(want) = expect["code"].as_str() {
                            assert_eq!(r.error, Some(want), "{at}: error code");
                        }
                        if let Some(j) = expect["same_body_as"].as_u64() {
                            assert_eq!(
                                Some(got),
                                outcomes[j as usize],
                                "{at}: same body as step {j}"
                            );
                        }
                    }
                }
                outcome = Some(got);
            }
            "pay_concurrent" => {
                let key = step["key"].as_str().unwrap();
                let (order, amount) = (
                    step["order"].as_u64().unwrap(),
                    step["amount"].as_u64().unwrap(),
                );
                let mut codes = Vec::new();
                let (id, first) = h.start(key, order, amount);
                assert_eq!(first, Start::New, "{at}");
                for _ in 1..step["count"].as_u64().unwrap() {
                    assert_eq!(h.start(key, order, amount).1, Start::Conflict, "{at}");
                    codes.extend([409]);
                }
                let Completion::Reply(r) = h.complete(id, key) else {
                    panic!("{at}: first start got no response")
                };
                codes.push(u64::from(r.code));
                codes.sort_unstable();
                let mut want: Vec<u64> = step["expect_statuses"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| v.as_u64().unwrap())
                    .collect();
                want.sort_unstable();
                assert_eq!(codes, want, "{at}: statuses");
            }
            "config" => {
                for (k, v) in step["config"].as_object().unwrap() {
                    h.config[k] = v.clone();
                }
            }
            "reset" => {
                h.pv.reset();
                h.keys.clear();
                h.seed = seed_of(&step["seed"]);
            }
            "snapshot" => {
                let (done, inflight) = h.pv.snapshot();
                let got: Vec<(String, &str)> = done
                    .iter()
                    .map(|&(id, s)| {
                        let key = h.keys.iter().find(|&(_, &v)| v == id).unwrap().0.clone();
                        (key, status_name(s))
                    })
                    .collect();
                let want: Vec<(String, &str)> = expect["payments"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|p| {
                        (
                            p["key"].as_str().unwrap().to_owned(),
                            p["status"].as_str().unwrap(),
                        )
                    })
                    .collect();
                assert_eq!(got, want, "{at}: payments");
                assert_eq!(
                    u64::from(inflight),
                    expect["inflight"].as_u64().unwrap(),
                    "{at}: inflight"
                );
            }
            op => panic!("{at}: unknown op {op}"),
        }
        outcomes.push(outcome);
    }
}

#[test]
fn fakepay_conformance_vectors_hold() {
    let root = testdata("conformance/fakepay.json");
    assert_eq!(root["version"], 1);
    let cases = root["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 7);
    for case in cases {
        replay_case(case);
    }
}
