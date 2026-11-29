//! FlashSale simulation schema: design (boxes + links), scenario, and output types.

mod design;
mod output;
mod scenario;

use std::borrow::Cow;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Deserializer, Serialize};

pub use design::{
    Backoff, BoxConfig, BoxSpec, CheckoutConfig, Design, Isolation, LbAlgorithm, Link,
    PaymentConfig, PerUserLimitCheck, PostgresConfig, RetryPolicy, Role, StockStrategy,
};
pub use output::{
    AbortReason, Check, CheckId, CheckStatus, DomainEvent, DomainEventKind, FlashSaleSummary,
    RejectReason, SkuOutcome,
};
pub use scenario::{Arrival, BuyersSpec, Scenario, Sku};

const IDENT_PATTERN: &str = "^[a-z][a-z0-9-]{0,31}$";

/// Box / SKU identifier matching `^[a-z][a-z0-9-]{0,31}$`.
#[derive(Serialize, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(transparent)]
pub struct Ident(String);

pub type BoxId = Ident;
pub type SkuId = Ident;

impl Ident {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<&str> for Ident {
    type Error = String;
    fn try_from(s: &str) -> Result<Self, String> {
        let b = s.as_bytes();
        let ok = (1..=32).contains(&b.len())
            && b[0].is_ascii_lowercase()
            && b[1..]
                .iter()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-');
        if ok {
            Ok(Ident(s.to_owned()))
        } else {
            Err(format!("identifier must match {IDENT_PATTERN}, got {s:?}"))
        }
    }
}

impl<'de> Deserialize<'de> for Ident {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = Cow::<str>::deserialize(d)?;
        Ident::try_from(&*s).map_err(serde::de::Error::custom)
    }
}

impl JsonSchema for Ident {
    fn schema_name() -> Cow<'static, str> {
        "Ident".into()
    }
    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({"type": "string", "pattern": IDENT_PATTERN})
    }
}

/// Request params for the FlashSale sim.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct FlashSaleParams {
    pub design: Design,
    pub scenario: Scenario,
}

#[cfg(test)]
mod tests {
    use super::*;

    const PRESET_SHAPE: &str = r#"{"design":{"boxes":[
  {"id":"buyers","kind":"buyers"},
  {"id":"lb","kind":"load_balancer","algorithm":"round_robin"},
  {"id":"checkout","kind":"checkout","replicas":2,"threads_per_replica":8,"pool_size":10,
   "app_time":{"kind":"constant","ns":2000000},"idempotency":true,"per_user_limit_check":"unique_constraint",
   "db_timeout_ms":5000,"retry":{"max_attempts":3,"backoff":{"kind":"exponential","base_ms":50,"cap_ms":500}}},
  {"id":"pg","kind":"postgres","isolation":"read_committed","max_connections":100,"cpu_cores":4,
   "stmt_time":{"kind":"constant","ns":300000},"commit_time":{"kind":"constant","ns":1000000},
   "strategy":{"kind":"optimistic","max_retries":5}},
  {"id":"pay","kind":"payment","latency":{"kind":"constant","ns":1000000},"fail_prob":0.02,"timeout_ms":2000}],
 "links":[{"from":"buyers","to":"lb","role":"http"},{"from":"lb","to":"checkout","role":"http"},
  {"from":"checkout","to":"pg","role":"stock_store"},{"from":"checkout","to":"pay","role":"payment_provider"}]},
 "scenario":{"skus":[{"id":"sku-0","stock":500,"per_user_limit":1}],
  "buyers":{"count":2000,"arrival":{"kind":"spike","window_ms":2000},"double_click_prob":0.05,
   "double_click_delay":{"kind":"uniform","min_ns":50000000,"max_ns":300000000},
   "think_time":{"kind":"constant","ns":0},
   "retry":{"max_attempts":3,"backoff":{"kind":"full_jitter","base_ms":200,"cap_ms":2000}},"timeout_ms":10000},
  "payment_window_ms":900000}}"#;

    #[test]
    fn params_round_trip_exactly() {
        let p: FlashSaleParams = serde_json::from_str(PRESET_SHAPE).unwrap();
        assert!(matches!(
            p.design.boxes[3].config,
            BoxConfig::Postgres(PostgresConfig {
                strategy: StockStrategy::Optimistic { max_retries: 5 },
                ..
            })
        ));
        let v: serde_json::Value = serde_json::from_str(PRESET_SHAPE).unwrap();
        assert_eq!(serde_json::to_value(&p).unwrap(), v);
    }
    #[test]
    fn ident_rules() {
        // the pattern allows 1 + 31 = 32 chars: the 32-char id is the longest valid one, 33 chars is too long
        for ok in [
            "a",
            "sku-0",
            "checkout-2",
            "a2345678901234567890123456789012",
        ] {
            assert!(Ident::try_from(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "0a",
            "A",
            "a_b",
            "a.b",
            "a23456789012345678901234567890123",
        ] {
            assert!(Ident::try_from(bad).is_err(), "{bad}");
        }
        let e = serde_json::from_str::<Ident>("\"Bad\"")
            .unwrap_err()
            .to_string();
        assert!(e.contains("^[a-z][a-z0-9-]{0,31}$"), "{e}");
    }
    #[test]
    fn unknown_fields_rejected_everywhere() {
        let base: serde_json::Value = serde_json::from_str(PRESET_SHAPE).unwrap();
        let cases: &[(&str, Option<&str>)] = &[
            ("", None),
            ("/design", None),
            ("/design/boxes/0", None),
            ("/design/boxes/1", None),
            ("/design/boxes/2", None),
            ("/design/boxes/3", None),
            ("/design/boxes/4", None),
            ("/design/links/0", None),
            ("/design/boxes/2/app_time", None),
            ("/design/boxes/2/retry", None),
            ("/design/boxes/2/retry/backoff", None),
            ("/design/boxes/2/retry/backoff", Some(r#"{"kind":"none"}"#)),
            ("/design/boxes/3/strategy", None),
            ("/design/boxes/3/strategy", Some(r#"{"kind":"naive_rmw"}"#)),
            (
                "/design/boxes/3/strategy",
                Some(r#"{"kind":"select_for_update"}"#),
            ),
            (
                "/design/boxes/3/strategy",
                Some(r#"{"kind":"conditional_update"}"#),
            ),
            ("/scenario", None),
            ("/scenario/skus/0", None),
            ("/scenario/buyers", None),
            ("/scenario/buyers/arrival", None),
            ("/scenario/buyers/double_click_delay", None),
            ("/scenario/buyers/retry", None),
            ("/scenario/buyers/retry/backoff", None),
        ];
        for (ptr, replace) in cases {
            let mut v = base.clone();
            let t = v.pointer_mut(ptr).unwrap();
            if let Some(r) = replace {
                *t = serde_json::from_str(r).unwrap();
            }
            t.as_object_mut().unwrap().insert("bogus".into(), 1.into());
            let e = serde_json::from_value::<FlashSaleParams>(v)
                .unwrap_err()
                .to_string();
            assert!(e.contains("bogus"), "{ptr} {replace:?}: {e}");
        }
    }
    #[test]
    fn domain_event_shape() {
        let e = DomainEvent {
            id: 7,
            t_ns: 9,
            box_id: Ident::try_from("pg").unwrap(),
            buyer: 3,
            attempt: 4,
            kind: DomainEventKind::Read {
                sku: Ident::try_from("sku-0").unwrap(),
                value: 1,
            },
        };
        assert_eq!(
            serde_json::to_value(&e).unwrap(),
            serde_json::json!(
        {"id":7,"t_ns":9,"box":"pg","buyer":3,"attempt":4,"kind":{"type":"read","sku":"sku-0","value":1}})
        );
    }
    #[test]
    fn event_kind_and_sku_shapes() {
        let kinds = [
            (DomainEventKind::Arrive, r#"{"type":"arrive"}"#),
            (
                DomainEventKind::Abort {
                    reason: AbortReason::SerializationFailure,
                },
                r#"{"type":"abort","reason":"serialization_failure"}"#,
            ),
            (
                DomainEventKind::Rejected {
                    reason: RejectReason::SoldOut,
                },
                r#"{"type":"rejected","reason":"sold_out"}"#,
            ),
        ];
        for (k, j) in kinds {
            let v: serde_json::Value = serde_json::from_str(j).unwrap();
            assert_eq!(serde_json::to_value(&k).unwrap(), v);
            assert_eq!(serde_json::from_value::<DomainEventKind>(v).unwrap(), k);
        }
        let j = r#"{"id":"sku-0","stock":5}"#;
        let sku: Sku = serde_json::from_str(j).unwrap();
        assert_eq!(serde_json::to_string(&sku).unwrap(), j);
    }
    #[test]
    fn check_shape() {
        let c = Check {
            id: CheckId::PaymentOrderMatch,
            status: CheckStatus::Warn,
            value: 0.5,
            witnesses: vec![vec![1, 2]],
        };
        assert_eq!(
            serde_json::to_value(&c).unwrap(),
            serde_json::json!(
        {"id":"payment_order_match","status":"warn","value":0.5,"witnesses":[[1,2]]})
        );
    }
}
