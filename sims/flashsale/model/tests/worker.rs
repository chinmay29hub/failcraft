mod common;

use common::{
    async_design, counter, go, max_gauge, nats, rabbit, scenario, sqs, summary, worker_patch,
};
use failcraft_schema::CheckStatus;

#[test]
fn crash_after_commit_duplicates_only_without_idempotency() {
    let dup = |idempotent: bool| {
        let mut d = async_design(rabbit(10, 20, true, 100_000));
        worker_patch(&mut d, 0.3, 100, 0.0, idempotent, 5_000_000);
        summary(&go(d, scenario(400, 100, 200), 60_000)).checks[2].clone() // duplicate_orders
    };
    let off = dup(false);
    assert_eq!(off.status, CheckStatus::Fail);
    assert!(!off.witnesses.is_empty());
    assert_eq!(dup(true).status, CheckStatus::Pass);
}

#[test]
fn poison_dead_letters_after_the_delivery_limit() {
    let mut d = async_design(rabbit(10, 5, true, 100_000));
    worker_patch(&mut d, 0.0, 100, 0.1, true, 5_000_000);
    let r = go(d, scenario(400, 100, 200), 60_000);
    let dead = counter(&r, r#"dead_letters_total{box="q"}"#);
    assert!(
        dead > 0
            && counter(&r, r#"redeliveries_total{box="q"}"#) >= 4 * dead
            && !r.summary.truncated
    );
}

#[test]
fn nats_ack_wait_redelivers_to_slow_live_workers() {
    let mut d = async_design(nats(10, 5, 1000));
    worker_patch(&mut d, 0.0, 100, 0.0, false, 50_000_000);
    let r = go(d, scenario(100, 100, 200), 60_000);
    assert!(counter(&r, r#"redeliveries_total{box="q"}"#) > 0);
    assert_eq!(summary(&r).checks[2].status, CheckStatus::Fail); // duplicates with no crash at all
}

#[test]
fn nats_max_ack_pending_stalls_delivery() {
    let r = go(
        async_design(nats(30_000, 5, 2)),
        scenario(400, 100, 50),
        60_000,
    );
    assert!(max_gauge(&r, r#"inflight{box="q"}"#) <= 2.0);
}

#[test]
fn sqs_visibility_timeout_feeds_the_dlq() {
    let mut d = async_design(sqs(10, 3, true));
    worker_patch(&mut d, 0.0, 100, 0.0, true, 50_000_000);
    assert!(
        counter(
            &go(d, scenario(100, 100, 200), 60_000),
            r#"dead_letters_total{box="q"}"#
        ) > 0
    );
}

#[test]
fn rabbitmq_requeues_a_crashed_workers_messages_at_once() {
    let mut d = async_design(rabbit(10, 20, true, 100_000));
    worker_patch(&mut d, 0.2, 1000, 0.0, true, 5_000_000);
    let r = go(d, scenario(400, 100, 200), 60_000);
    assert!(counter(&r, r#"redeliveries_total{box="q"}"#) > 0);
    assert_eq!(r.engine.model().stock_view(0).confirmed, 100);
}
