use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::Backoff;
use crate::Dist;

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ClusterConfig {
    pub nodes: u32,
    pub node_cpu_millis: u32,
    pub node_memory_mib: u32,
    pub node_autoscaler: NodeAutoscaler,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum NodeAutoscaler {
    None {},
    Karpenter {
        max_nodes: u32,
        provision_time: Dist,
    },
    ClusterAutoscaler {
        max_nodes: u32,
        provision_time: Dist,
    },
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct DeploymentConfig {
    #[serde(default)]
    pub cpu_request_millis: Option<u32>,
    #[serde(default)]
    pub cpu_limit_millis: Option<u32>,
    pub memory_request_mib: u32,
    pub startup: PodStartup,
    pub termination: Termination,
    pub rollout: Rollout,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PodStartup {
    pub scheduling: Dist,
    pub image_pull: Dist,
    pub app_init: Dist,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Termination {
    pub pre_stop_ms: u32,
    pub grace_ms: u32,
    pub endpoint_lag_ms: u32,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Rollout {
    None {},
    RollingUpdate {
        at_ms: u32,
        max_surge_pct: u32,
        max_unavailable_pct: u32,
        #[serde(default)]
        set_replicas: Option<u32>,
    },
    /// Argo Rollouts canary: `steps` walk the share of traffic the new version serves. While a
    /// weight is held the new version runs `ceil(weight * stable replicas)` extra pods; promotion
    /// or abort removes them.
    Canary {
        at_ms: u32,
        steps: Vec<CanaryStep>,
        /// Fraction of the new version's requests that fail (a bad release).
        #[serde(default)]
        error_rate: f64,
        /// Rolls the release back (weight 0) from this time on.
        #[serde(default)]
        abort_at_ms: Option<u32>,
    },
    /// Argo Rollouts blue-green: the preview (green) runs a full second set of pods from `at_ms`
    /// but takes no traffic until promotion; promotion or abort removes the extra set.
    BlueGreen {
        at_ms: u32,
        /// Promote this long after `at_ms`; `None` waits for a manual promotion (never).
        #[serde(default)]
        auto_promotion_ms: Option<u32>,
        #[serde(default)]
        error_rate: f64,
        /// Switches the active service back to blue from this time on.
        #[serde(default)]
        abort_at_ms: Option<u32>,
    },
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum CanaryStep {
    SetWeight {
        weight_pct: u32,
    },
    /// `None` pauses until a manual promotion (never, in a run).
    Pause {
        #[serde(default)]
        duration_ms: Option<u32>,
    },
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct AutoscalerConfig {
    pub min_replicas: u32,
    pub max_replicas: u32,
    pub metric: ScaleMetric,
    pub scale_down_window_ms: u32,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ScaleMetric {
    Cpu {
        target_pct: u32,
        source: CpuSource,
    },
    QueueLag {
        lag_threshold: u32,
        activation_lag_threshold: u32,
        allow_idle_consumers: bool,
        polling_interval_ms: u32,
        cooldown_ms: u32,
    },
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CpuSource {
    Resource,
    ContainerResource,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct HealthProbesConfig {
    pub liveness: Probe,
    pub readiness: Probe,
    pub startup: Probe,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Probe {
    pub enabled: bool,
    pub check: ProbeCheck,
    pub initial_delay_ms: u32,
    pub period_ms: u32,
    pub timeout_ms: u32,
    pub failure_threshold: u32,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProbeCheck {
    Process,
    Database,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct HopRetry {
    pub retries: u32,
    pub per_try_timeout_ms: u32,
    pub backoff: Backoff,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct GatewayConfig {
    pub timeout_ms: u32,
    pub retry: HopRetry,
    #[serde(default, skip_serializing_if = "super::design::is_default")]
    pub tech: GatewayTech,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GatewayTech {
    #[default]
    EnvoyGateway,
    Traefik,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ServiceMeshConfig {
    pub retry: HopRetry,
    pub retry_budget_pct: u32,
    pub outlier: OutlierEjection,
    pub sidecar: Sidecar,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct OutlierEjection {
    pub enabled: bool,
    pub consecutive_5xx: u32,
    pub base_ejection_ms: u32,
    pub max_ejection_pct: u32,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Sidecar {
    pub max_concurrency: u32,
    pub max_pending: u32,
    pub cpu_request_millis: u32,
    pub cpu_limit_millis: u32,
    pub cpu_per_request: Dist,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ChaosConfig {
    pub target: ChaosTarget,
    pub at_ms: u32,
    pub fault: ChaosFault,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ChaosTarget {
    Checkout,
    StockStore,
    PaymentProvider,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ChaosFault {
    PodKill { count: u32 },
    Latency { duration_ms: u32, add: Dist },
    Loss { duration_ms: u32, prob: f64 },
    Reset { duration_ms: u32, prob: f64 },
    Partition { duration_ms: u32 },
}
