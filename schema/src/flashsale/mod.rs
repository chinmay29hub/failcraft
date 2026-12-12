//! FlashSale simulation schema: design (boxes + links), scenario, and output types.

mod design;
mod k8s;
mod output;
mod real;
mod scenario;

use std::borrow::Cow;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Deserializer, Serialize};

pub use design::{
    Backoff, BoxConfig, BoxSpec, Broker, CacheKvConfig, Capture, CheckoutConfig,
    ConnectionPoolerConfig, Design, DistributedSqlConfig, DsqlFlavor, GcPause, Isolation,
    KafkaConsumer, KvFlavor, LbAlgorithm, Link, LockScope, MysqlConfig, NosqlConfig, NosqlFlavor,
    OffsetCommit, OnEmpty, OutboxMode, OutboxRelayConfig, PartitionKey, PaymentConfig, PendingMode,
    PerUserLimitCheck, PoolMode, PoolerFlavor, PostgresConfig, QueueStreamConfig, Rebalance,
    ReconcilerConfig, Replication, ReservationExpiryConfig, RetryPolicy, Role, StatusCheck,
    StockCheck, StockStrategy, Webhooks, WorkerConfig, no_retry,
};
pub use k8s::{
    AutoscalerConfig, ChaosConfig, ChaosFault, ChaosTarget, ClusterConfig, CpuSource,
    DeploymentConfig, GatewayConfig, HealthProbesConfig, HopRetry, NodeAutoscaler, OutlierEjection,
    PodStartup, Probe, ProbeCheck, Rollout, ScaleMetric, ServiceMeshConfig, Sidecar, Termination,
};
pub use output::{
    AbortReason, Check, CheckId, CheckStatus, DeploymentOutcome, DomainEvent, DomainEventKind,
    FlashSaleSummary, K8sSummary, PaymentEvent, PodEvent, PodEventKind, RejectReason, ScaleEvent,
    SkuOutcome, Uncertainty,
};
pub use real::{
    BuyerPlan, BuyerSchedule, DbSnapshot, LedgerEntry, OrderRow, OrderStatus, Outcome,
    PaymentRecord, PaymentStatus, RealRunInput, RequestKind, SkuRow,
};
pub use scenario::{Arrival, BuyersSpec, Fault, FaultKind, Scenario, Sku};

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
            estimate: false,
            uncertainty: None,
        };
        assert_eq!(
            serde_json::to_value(&c).unwrap(),
            serde_json::json!(
        {"id":"payment_order_match","status":"warn","value":0.5,"witnesses":[[1,2]]})
        );
        let est = Check {
            estimate: true,
            ..c.clone()
        };
        let v = serde_json::to_value(&est).unwrap();
        assert_eq!(v["estimate"], true);
        let mut no_flag = v;
        no_flag.as_object_mut().unwrap().remove("estimate");
        assert_eq!(serde_json::from_value::<Check>(no_flag).unwrap(), c);
    }
    #[test]
    fn check_uncertainty_is_optional() {
        use serde_json::json;
        let c: Check = serde_json::from_value(
            json!({"id":"oversold","status":"pass","value":0.0,"witnesses":[]}),
        )
        .unwrap();
        assert_eq!(c.uncertainty, None);
        assert!(!serde_json::to_string(&c).unwrap().contains("uncertainty"));
        let e = Check {
            estimate: true,
            uncertainty: Some(Uncertainty { lo: 1.5, hi: 9.0 }),
            ..c
        };
        assert_eq!(
            serde_json::to_value(&e).unwrap()["uncertainty"],
            json!({"lo":1.5,"hi":9.0})
        );
    }

    const P2B_SHAPE: &str = r#"{"design":{"boxes":[
  {"id":"buyers","kind":"buyers"},
  {"id":"checkout","kind":"checkout","replicas":1,"threads_per_replica":4,"pool_size":4,
   "app_time":{"kind":"constant","ns":2000000},"idempotency":true,"per_user_limit_check":"locking_read",
   "db_timeout_ms":5000,"retry":{"max_attempts":3,"backoff":{"kind":"none"}},
   "gc_pause":{"kind":"pauses","prob":0.01,"duration":{"kind":"constant","ns":300000000}},
   "stock_check":"replica","payment_retry":{"max_attempts":2,"backoff":{"kind":"fixed","ms":100}}},
  {"id":"my","kind":"mysql","isolation":"repeatable_read","max_connections":151,"cpu_cores":4,
   "stmt_time":{"kind":"constant","ns":300000},"commit_time":{"kind":"constant","ns":1000000},
   "strategy":{"kind":"redis_lock","ttl_ms":100,"fencing":true},"deadlock_detect":true,
   "deadlock_check_ns":1000,"lock_wait_timeout_ms":50000,
   "replication":{"kind":"async","replicas":2,"lag":{"kind":"exponential","mean_ns":5000000}}},
  {"id":"ti","kind":"distributed_sql","flavor":{"kind":"tidb","tso_time":{"kind":"constant","ns":500000}},
   "isolation":"read_committed","max_connections":300,"nodes":3,"cores_per_node":2,
   "stmt_time":{"kind":"constant","ns":500000},"commit_time":{"kind":"constant","ns":1000000},
   "raft_rtt":{"kind":"constant","ns":2000000},"strategy":{"kind":"bucketed","buckets":8,"probes":2}},
  {"id":"cas","kind":"nosql","flavor":{"kind":"cassandra_lwt","rounds":4,"rtt":{"kind":"constant","ns":1000000},
   "cas_timeout_ms":1000},"op_time":{"kind":"constant","ns":3000000},"strategy":{"kind":"conditional_update"}},
  {"id":"bouncer","kind":"connection_pooler","flavor":"proxysql","mode":"transaction","pool_size":20,
   "max_client_conn":1000,"pin_prob":0.1},
  {"id":"mc","kind":"cache_kv","flavor":"memcached","cmd_time":{"kind":"constant","ns":20000},
   "script_time":{"kind":"constant","ns":50000},"strategy":{"kind":"kv_decr"}},
  {"id":"rabbit","kind":"queue_stream","broker":{"kind":"rabbitmq","prefetch":10,"delivery_limit":20,
   "dead_letter":true,"memory_alarm_msgs":100000},"publish_time":{"kind":"constant","ns":1000000},
   "deliver_time":{"kind":"constant","ns":1000000}},
  {"id":"worker","kind":"worker","replicas":2,"concurrency":4,"pool_size":4,
   "process_time":{"kind":"constant","ns":5000000},"db_timeout_ms":5000,
   "retry":{"max_attempts":3,"backoff":{"kind":"none"}},"idempotent":false,"crash_prob":0.01,
   "restart_ms":5000,"poison_prob":0.001},
  {"id":"relay","kind":"outbox_relay","mode":{"kind":"cdc","lag":{"kind":"constant","ns":50000000}},
   "crash_prob":0.0,"restart_ms":5000},
  {"id":"recon","kind":"reconciler","interval_ms":5000,"repair_stock":true,"repair_payments":false,
   "settle_after_ms":10000},
  {"id":"expiry","kind":"reservation_expiry","interval_ms":1000,"batch":100},
  {"id":"pay","kind":"payment","latency":{"kind":"constant","ns":1000000},"fail_prob":0.02,"timeout_ms":2000,
   "error_prob":0.01,"unknown_outcome_prob":0.01,"rate_limit_per_s":100,
   "capture":{"kind":"delayed","after_ms":1000,"auto_void_ms":259200000},
   "pending":{"kind":"on","prob":0.1,"settle":{"kind":"constant","ns":60000000000},"settle_fail_prob":0.1,
              "status_check":{"first_after_ms":60000,"interval_ms":30000,"max_checks":3}},
   "webhooks":{"kind":"on","delay":{"kind":"constant","ns":1000000000},"duplicate_prob":0.1,
               "late_auth_prob":0.005,"late_auth_delay":{"kind":"constant","ns":600000000000}}}],
 "links":[{"from":"checkout","to":"my","role":"stock_store"},{"from":"worker","to":"my","role":"order_store"},
  {"from":"checkout","to":"rabbit","role":"queue_producer"},{"from":"worker","to":"rabbit","role":"queue_consumer"},
  {"from":"checkout","to":"mc","role":"lock_backend"},{"from":"relay","to":"my","role":"outbox_source"},
  {"from":"bouncer","to":"my","role":"upstream"}]},
 "scenario":{"skus":[{"id":"sku-0","stock":500}],
  "buyers":{"count":10,"arrival":{"kind":"uniform","window_ms":1000},"double_click_prob":0.0,
   "double_click_delay":{"kind":"constant","ns":0},"think_time":{"kind":"constant","ns":0},
   "retry":{"max_attempts":1,"backoff":{"kind":"none"}},"timeout_ms":10000},
  "payment_window_ms":900000,
  "faults":[{"at_ms":5000,"target":"stock_store","kind":{"kind":"failover"}}]}}"#;

    #[test]
    fn p2b_params_round_trip_exactly() {
        let p: FlashSaleParams = serde_json::from_str(P2B_SHAPE).unwrap();
        assert!(matches!(
            p.design.boxes[2].config,
            BoxConfig::Mysql(MysqlConfig {
                strategy: StockStrategy::RedisLock {
                    ttl_ms: 100,
                    fencing: true
                },
                ..
            })
        ));
        assert_eq!(
            p.scenario.faults,
            vec![Fault {
                at_ms: 5000,
                target: Role::StockStore,
                kind: FaultKind::Failover {}
            }]
        );
        let v: serde_json::Value = serde_json::from_str(P2B_SHAPE).unwrap();
        assert_eq!(serde_json::to_value(&p).unwrap(), v);
    }
    #[test]
    fn p2a_defaults_are_omitted() {
        let p: FlashSaleParams = serde_json::from_str(PRESET_SHAPE).unwrap();
        let v = serde_json::to_value(&p).unwrap();
        for (ptr, key) in [
            ("/design/boxes/2", "gc_pause"),
            ("/design/boxes/2", "stock_check"),
            ("/design/boxes/2", "payment_retry"),
            ("/design/boxes/3", "replication"),
            ("/design/boxes/4", "error_prob"),
            ("/design/boxes/4", "capture"),
            ("/design/boxes/4", "pending"),
            ("/design/boxes/4", "webhooks"),
            ("/scenario", "faults"),
        ] {
            assert!(
                v.pointer(ptr).unwrap().get(key).is_none(),
                "{ptr} has {key}"
            );
        }
    }
    #[test]
    fn unknown_fields_rejected_in_p2b_types() {
        let base: serde_json::Value = serde_json::from_str(P2B_SHAPE).unwrap();
        for ptr in [
            "/design/boxes/2",
            "/design/boxes/2/replication",
            "/design/boxes/3/flavor",
            "/design/boxes/4/flavor",
            "/design/boxes/5",
            "/design/boxes/6",
            "/design/boxes/7/broker",
            "/design/boxes/8",
            "/design/boxes/9/mode",
            "/design/boxes/10",
            "/design/boxes/11",
            "/design/boxes/12/pending",
            "/design/boxes/12/pending/status_check",
            "/design/boxes/12/webhooks",
            "/design/boxes/1/gc_pause",
            "/scenario/faults/0",
            "/scenario/faults/0/kind",
            "/design/boxes/2/strategy",
        ] {
            let mut v = base.clone();
            v.pointer_mut(ptr)
                .unwrap()
                .as_object_mut()
                .unwrap()
                .insert("bogus".into(), 1.into());
            let e = serde_json::from_value::<FlashSaleParams>(v)
                .unwrap_err()
                .to_string();
            assert!(e.contains("bogus"), "{ptr}: {e}");
        }
    }
    #[test]
    fn p2b_output_shapes() {
        let sku = || Ident::try_from("sku-0").unwrap();
        let ev = |kind| {
            serde_json::to_value(DomainEvent {
                id: 1,
                t_ns: 2,
                box_id: Ident::try_from("kv").unwrap(),
                buyer: 3,
                attempt: 4,
                kind,
            })
            .unwrap()["kind"]
                .clone()
        };
        assert_eq!(
            ev(DomainEventKind::Reserved {
                sku: sku(),
                value: 9
            }),
            serde_json::json!({"type":"reserved","sku":"sku-0","value":9})
        );
        assert_eq!(
            ev(DomainEventKind::Failover { lost: 3 }),
            serde_json::json!({"type":"failover","lost":3})
        );
        assert_eq!(
            ev(DomainEventKind::Webhook {
                status: PaymentEvent::Captured
            }),
            serde_json::json!({"type":"webhook","status":"captured"})
        );
        assert_eq!(
            serde_json::to_value(AbortReason::CasTimeout).unwrap(),
            "cas_timeout"
        );
        let o = SkuOutcome {
            id: sku(),
            initial: 1,
            confirmed: 1,
            true_remaining: 0,
            row_value: 0,
            cache_value: None,
        };
        assert!(
            serde_json::to_value(&o)
                .unwrap()
                .get("cache_value")
                .is_none()
        );
    }

    const K8S_SHAPE: &str = r#"{"design":{"boxes":[
  {"id":"buyers","kind":"buyers"},
  {"id":"lb","kind":"load_balancer","algorithm":"round_robin"},
  {"id":"checkout","kind":"checkout","replicas":2,"threads_per_replica":8,"pool_size":10,
   "app_time":{"kind":"constant","ns":2000000},"idempotency":true,"per_user_limit_check":"unique_constraint",
   "db_timeout_ms":5000,"retry":{"max_attempts":3,"backoff":{"kind":"exponential","base_ms":50,"cap_ms":500}}},
  {"id":"pg","kind":"postgres","isolation":"read_committed","max_connections":100,"cpu_cores":4,
   "stmt_time":{"kind":"constant","ns":300000},"commit_time":{"kind":"constant","ns":1000000},
   "strategy":{"kind":"optimistic","max_retries":5}},
  {"id":"pay","kind":"payment","latency":{"kind":"constant","ns":1000000},"fail_prob":0.02,"timeout_ms":2000},
  {"id":"k8s","kind":"cluster","nodes":2,"node_cpu_millis":2000,"node_memory_mib":4096,
   "node_autoscaler":{"kind":"karpenter","max_nodes":8,"provision_time":{"kind":"constant","ns":45000000000}}},
  {"id":"dep","kind":"deployment","cpu_request_millis":500,"cpu_limit_millis":1000,"memory_request_mib":256,
   "startup":{"scheduling":{"kind":"constant","ns":100000000},"image_pull":{"kind":"constant","ns":2000000000},"app_init":{"kind":"constant","ns":500000000}},
   "termination":{"pre_stop_ms":5000,"grace_ms":30000,"endpoint_lag_ms":2000},
   "rollout":{"kind":"rolling_update","at_ms":10000,"max_surge_pct":25,"max_unavailable_pct":25,"set_replicas":null}},
  {"id":"hpa","kind":"autoscaler","min_replicas":2,"max_replicas":10,
   "metric":{"kind":"cpu","target_pct":60,"source":"resource"},"scale_down_window_ms":300000},
  {"id":"probes","kind":"health_probes",
   "liveness":{"enabled":true,"check":"process","initial_delay_ms":1000,"period_ms":10000,"timeout_ms":1000,"failure_threshold":3},
   "readiness":{"enabled":true,"check":"database","initial_delay_ms":0,"period_ms":10000,"timeout_ms":1000,"failure_threshold":3},
   "startup":{"enabled":false,"check":"process","initial_delay_ms":0,"period_ms":10000,"timeout_ms":1000,"failure_threshold":3}},
  {"id":"gw","kind":"gateway","timeout_ms":5000,"retry":{"retries":2,"per_try_timeout_ms":1000,"backoff":{"kind":"fixed","ms":50}}},
  {"id":"mesh","kind":"service_mesh","retry":{"retries":1,"per_try_timeout_ms":500,"backoff":{"kind":"none"}},"retry_budget_pct":20,
   "outlier":{"enabled":true,"consecutive_5xx":5,"base_ejection_ms":30000,"max_ejection_pct":10},
   "sidecar":{"max_concurrency":64,"max_pending":64,"cpu_request_millis":100,"cpu_limit_millis":200,"cpu_per_request":{"kind":"constant","ns":500000}}},
  {"id":"chaos","kind":"chaos","target":"checkout","at_ms":5000,"fault":{"kind":"partition","duration_ms":1000}}],
 "links":[{"from":"buyers","to":"gw","role":"http"},{"from":"gw","to":"lb","role":"http"},
  {"from":"lb","to":"checkout","role":"http"},{"from":"checkout","to":"pg","role":"stock_store"},
  {"from":"checkout","to":"pay","role":"payment_provider"},
  {"from":"dep","to":"checkout","role":"manages"},{"from":"hpa","to":"dep","role":"scales"},
  {"from":"probes","to":"dep","role":"probes"},{"from":"mesh","to":"dep","role":"sidecar"}]},
 "scenario":{"skus":[{"id":"sku-0","stock":500,"per_user_limit":1}],
  "buyers":{"count":2000,"arrival":{"kind":"spike","window_ms":2000},"double_click_prob":0.05,
   "double_click_delay":{"kind":"uniform","min_ns":50000000,"max_ns":300000000},
   "think_time":{"kind":"constant","ns":0},
   "retry":{"max_attempts":3,"backoff":{"kind":"full_jitter","base_ms":200,"cap_ms":2000}},"timeout_ms":10000},
  "payment_window_ms":900000}}"#;

    #[test]
    fn k8s_params_round_trip_exactly() {
        let p: FlashSaleParams = serde_json::from_str(K8S_SHAPE).unwrap();
        let v: serde_json::Value = serde_json::from_str(K8S_SHAPE).unwrap();
        assert_eq!(serde_json::to_value(&p).unwrap(), v);
        assert!(p.design.boxes.iter().any(|b| matches!(
            b.config,
            BoxConfig::Chaos(ChaosConfig {
                fault: ChaosFault::Partition { duration_ms: 1000 },
                ..
            })
        )));
    }

    #[test]
    fn k8s_unknown_fields_rejected_everywhere() {
        let base: serde_json::Value = serde_json::from_str(K8S_SHAPE).unwrap();
        for ptr in [
            "/design/boxes/5",
            "/design/boxes/5/node_autoscaler",
            "/design/boxes/6",
            "/design/boxes/6/startup",
            "/design/boxes/6/termination",
            "/design/boxes/6/rollout",
            "/design/boxes/7",
            "/design/boxes/7/metric",
            "/design/boxes/8",
            "/design/boxes/8/liveness",
            "/design/boxes/9",
            "/design/boxes/9/retry",
            "/design/boxes/10",
            "/design/boxes/10/retry",
            "/design/boxes/10/outlier",
            "/design/boxes/10/sidecar",
            "/design/boxes/11",
            "/design/boxes/11/fault",
        ] {
            let mut v = base.clone();
            v.pointer_mut(ptr)
                .unwrap()
                .as_object_mut()
                .unwrap()
                .insert("bogus".into(), 1.into());
            let e = serde_json::from_value::<FlashSaleParams>(v)
                .unwrap_err()
                .to_string();
            assert!(e.contains("bogus"), "{ptr}: {e}");
        }
        // Variant swaps
        let mut sw = base.clone();
        sw.pointer_mut("/design/boxes/5/node_autoscaler").unwrap()
            .clone_from(&serde_json::json!({"kind":"cluster_autoscaler","max_nodes":4,"provision_time":{"kind":"constant","ns":1000},"bogus":1}));
        assert!(
            serde_json::from_value::<FlashSaleParams>(sw)
                .unwrap_err()
                .to_string()
                .contains("bogus")
        );

        let mut sw = base.clone();
        *sw.pointer_mut("/design/boxes/7/metric").unwrap() = serde_json::json!({"kind":"queue_lag","lag_threshold":10,"activation_lag_threshold":0,"allow_idle_consumers":false,"polling_interval_ms":30000,"cooldown_ms":300000,"bogus":1});
        assert!(
            serde_json::from_value::<FlashSaleParams>(sw)
                .unwrap_err()
                .to_string()
                .contains("bogus")
        );

        for fault in [
            serde_json::json!({"kind":"pod_kill","count":1,"bogus":1}),
            serde_json::json!({"kind":"latency","duration_ms":10,"add":{"kind":"constant","ns":1},"bogus":1}),
            serde_json::json!({"kind":"loss","duration_ms":10,"prob":0.5,"bogus":1}),
            serde_json::json!({"kind":"reset","duration_ms":10,"prob":0.5,"bogus":1}),
        ] {
            let mut sw = base.clone();
            *sw.pointer_mut("/design/boxes/11/fault").unwrap() = fault;
            assert!(
                serde_json::from_value::<FlashSaleParams>(sw)
                    .unwrap_err()
                    .to_string()
                    .contains("bogus")
            );
        }
    }

    #[test]
    fn summary_without_k8s_serializes_unchanged() {
        let s: FlashSaleSummary = serde_json::from_value(serde_json::json!({
            "checks": [],
            "witness_events": [],
            "skus": [],
            "latency": {"count":0,"p50_ns":0,"p95_ns":0,"p99_ns":0,"max_ns":0}
        }))
        .unwrap();
        assert!(s.k8s.is_none());
        assert!(serde_json::to_value(&s).unwrap().get("k8s").is_none());
    }

    #[test]
    fn pod_event_shape() {
        let e = PodEvent {
            t_ns: 5,
            box_id: Ident::try_from("dep").unwrap(),
            pod: 2,
            kind: PodEventKind::NotReady,
        };
        assert_eq!(
            serde_json::to_value(&e).unwrap(),
            serde_json::json!({"t_ns":5,"box":"dep","pod":2,"kind":"not_ready"})
        );
        assert_eq!(
            serde_json::to_value(AbortReason::ConnectionReset).unwrap(),
            serde_json::json!("connection_reset")
        );
    }
}
