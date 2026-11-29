use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::Dist;

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ToyParams {
    pub arrival_rate_per_s: f64,
    /// Rate of the exponential service time; ignored when `service_dist` is set.
    pub service_rate_per_s: f64,
    /// Service-time distribution; overrides the exponential one from `service_rate_per_s`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_dist: Option<Dist>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn service_dist_is_optional_and_strict() {
        let p: ToyParams =
            serde_json::from_value(json!({"arrival_rate_per_s":1,"service_rate_per_s":2})).unwrap();
        assert_eq!(p.service_dist, None);
        assert!(
            serde_json::to_value(&p)
                .unwrap()
                .get("service_dist")
                .is_none()
        );
        let bad = json!({"arrival_rate_per_s":1,"service_rate_per_s":2,"service_rate":3});
        let e = serde_json::from_value::<ToyParams>(bad)
            .unwrap_err()
            .to_string();
        assert!(e.contains("unknown field `service_rate`"), "{e}");
    }
}
