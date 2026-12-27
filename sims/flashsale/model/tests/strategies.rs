//! Strategies 1–4 under READ COMMITTED, arrivals, load balancing, trace keys and backoff.
//! Constant service times make every outcome seed-independent.

mod common;

use common::{Run, request, run, scenario, set, tiny, try_build};
use failcraft_schema::Backoff;
use failcraft_sim_flashsale::{Event, backoff_ns};
use serde_json::{Value, json};

fn go(strategy: Value, stock: u64) -> Run {
    run(&request(
        tiny(strategy, "read_committed"),
        scenario(2, stock, 1),
        "000000000000002a",
        60_000,
    ))
}

#[test]
fn naive_rc_two_concurrent_buyers_lose_an_update() {
    let r = go(json!({"kind":"naive_rmw"}), 1);
    let s = r.engine.model().stock_view(0);
    assert_eq!(
        (s.confirmed, s.row_value, s.true_remaining, s.lost_updates),
        (2, 0, -1, 1)
    );
}

#[test]
fn select_for_update_serializes() {
    let r = go(json!({"kind":"select_for_update"}), 1);
    let (s, o) = (
        r.engine.model().stock_view(0),
        r.engine.model().outcome_counts(),
    );
    assert_eq!(
        (s.confirmed, s.lost_updates, o.ok, o.sold_out),
        (1, 0, 1, 1)
    );
    assert!(o.lock_waits >= 1);
}

#[test]
fn optimistic_conflict_reruns() {
    let r = go(json!({"kind":"optimistic","max_retries":3}), 2);
    let (s, o) = (
        r.engine.model().stock_view(0),
        r.engine.model().outcome_counts(),
    );
    assert_eq!(
        (
            s.confirmed,
            s.row_value,
            o.optimistic_conflicts,
            s.lost_updates
        ),
        (2, 0, 1, 0)
    );
    let r = go(json!({"kind":"optimistic","max_retries":3}), 1);
    let o = r.engine.model().outcome_counts();
    assert_eq!((o.ok, o.sold_out, o.optimistic_conflicts), (1, 1, 1));
}

#[test]
fn conditional_update_rc_rechecks_after_wait() {
    let o = go(json!({"kind":"conditional_update"}), 1)
        .engine
        .model()
        .outcome_counts();
    assert_eq!((o.ok, o.sold_out, o.serialization_failures), (1, 1, 0));
    assert_eq!(
        go(json!({"kind":"conditional_update"}), 2)
            .engine
            .model()
            .stock_view(0)
            .confirmed,
        2
    );
}

#[test]
fn arrivals_are_design_independent_and_spike_shaped() {
    let mut sc = scenario(10_000, 500, 2000);
    set(
        &mut sc,
        "/buyers/arrival",
        json!({"kind":"spike","window_ms":2000}),
    );
    let a = try_build(&request(
        tiny(json!({"kind":"naive_rmw"}), "read_committed"),
        sc.clone(),
        "00000000000000aa",
        1,
    ))
    .unwrap();
    let b = try_build(&request(
        tiny(json!({"kind":"conditional_update"}), "repeatable_read"),
        sc,
        "00000000000000aa",
        1,
    ))
    .unwrap();
    assert_eq!(a.model().arrival_order(), b.model().arrival_order());
    let order = a.model().arrival_order();
    assert!(order.windows(2).all(|w| w[0] < w[1]));
    let first_half = order.iter().filter(|(t, _)| *t < 1_000_000_000).count() as f64 / 10_000.0;
    assert!((first_half - 0.75).abs() < 0.02, "{first_half}"); // triangular spike: F(W/2) = 0.75
}

#[test]
fn waves_arrivals_fall_inside_their_wave() {
    // buyer i joins wave i mod 3; wave k spans [k·(window+gap), k·(window+gap) + window)
    let mut sc = scenario(300, 10, 100);
    set(
        &mut sc,
        "/buyers/arrival",
        json!({"kind":"waves","count":3,"window_ms":100,"gap_ms":900}),
    );
    let e = try_build(&request(
        tiny(json!({"kind":"naive_rmw"}), "read_committed"),
        sc,
        "000000000000002a",
        1,
    ))
    .unwrap();
    for &(t, b) in e.model().arrival_order() {
        let start = u64::from(b % 3) * 1_000_000_000;
        assert!(
            (start..start + 100_000_000).contains(&t),
            "buyer {b} at {t}"
        );
    }
}

#[test]
fn lb_algorithms_distribute() {
    for (alg, check) in [("round_robin", 0u8), ("least_conn", 1), ("p2c", 2)] {
        let mut d = tiny(json!({"kind":"conditional_update"}), "read_committed");
        set(&mut d, "/boxes/1/replicas", json!(2)); // tiny(): boxes = [buyers, checkout, pg]
        d["boxes"]
            .as_array_mut()
            .unwrap()
            .insert(1, json!({"id":"lb","kind":"load_balancer","algorithm":alg}));
        set(&mut d, "/links/0/to", json!("lb"));
        d["links"]
            .as_array_mut()
            .unwrap()
            .push(json!({"from":"lb","to":"checkout","role":"http"}));
        let per = run(&request(
            d,
            scenario(100, 1000, 1000),
            "000000000000002a",
            60_000,
        ))
        .engine
        .model()
        .replica_requests();
        match check {
            0 => assert_eq!(per, vec![50, 50]),
            _ => assert!(
                per.iter().all(|&n| n > 0) && per.iter().sum::<u64>() == 100,
                "{alg}: {per:?}"
            ),
        }
    }
}

#[test]
fn trace_keys_encode_identity() {
    use failcraft_engine_core::Traceable;
    assert_ne!(
        Event::StmtDone { txn: 1, seq: 1 }.trace_key(),
        Event::StmtDone { txn: 2, seq: 1 }.trace_key()
    );
    assert_ne!(
        Event::Send { attempt: 7 }.trace_key(),
        Event::ClientTimeout {
            attempt: 7,
            tgen: 0
        }
        .trace_key()
    );
}

#[test]
fn backoff_bounds() {
    use failcraft_engine_core::{Xoshiro256PlusPlus, rand_core::SeedableRng};
    let mut r = Xoshiro256PlusPlus::seed_from_u64(1);
    assert_eq!(backoff_ns(&Backoff::None {}, 3, 0, &mut r), 0);
    assert_eq!(
        backoff_ns(&Backoff::Fixed { ms: 7 }, 3, 0, &mut r),
        7_000_000
    );
    let e = Backoff::Exponential {
        base_ms: 50,
        cap_ms: 500,
    };
    assert_eq!(
        [1, 2, 3, 4, 5, 64].map(|n| backoff_ns(&e, n, 0, &mut r)),
        [50, 100, 200, 400, 500, 500].map(|ms| ms * 1_000_000)
    );
    let j = Backoff::FullJitter {
        base_ms: 200,
        cap_ms: 2000,
    };
    assert!((1..=10).all(|n| backoff_ns(&j, n, 0, &mut r) <= 2_000_000_000));
}

#[test]
fn same_request_same_hash() {
    let req = request(
        tiny(json!({"kind":"naive_rmw"}), "read_committed"),
        scenario(200, 50, 100),
        "000000000000002a",
        60_000,
    );
    assert_eq!(run(&req).summary.result_hash, run(&req).summary.result_hash);
}
