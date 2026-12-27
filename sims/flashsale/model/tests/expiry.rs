mod common;

use failcraft_schema::CheckStatus;
use serde_json::json;

use common::{counter, go, pay_counter, scenario_file, set, summary, ttl_design};

#[test]
fn expiry_releases_unpaid_holds_and_refunds_late_captures() {
    let r = go(
        ttl_design(true),
        scenario_file("reservation-ttl-demo"),
        60_000,
    );
    let expired = counter(&r, r#"expired_total{box="expiry"}"#);
    assert!(expired > 0);
    assert_eq!(pay_counter(&r, "refunded"), expired);
    assert_eq!(summary(&r).checks[4].status, CheckStatus::Pass);
}

#[test]
fn without_expiry_the_p2a_window_applies() {
    let r = go(
        ttl_design(false),
        scenario_file("reservation-ttl-demo"),
        60_000,
    );
    assert_eq!(summary(&r).checks[4].status, CheckStatus::Fail);
}

#[test]
fn expired_units_are_sold_again() {
    let r = go(
        ttl_design(true),
        scenario_file("reservation-ttl-demo"),
        60_000,
    );
    assert!(r.engine.model().stock_view(0).orders_created > 50);
}

#[test]
fn the_batch_bounds_each_tick() {
    let mut d = ttl_design(true);
    set(&mut d, "/boxes/4/batch", json!(1));
    assert!(
        counter(
            &go(d, scenario_file("reservation-ttl-demo"), 60_000),
            r#"expired_total{box="expiry"}"#,
        ) <= 60
    );
}
