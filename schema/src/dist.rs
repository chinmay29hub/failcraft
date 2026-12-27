use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Duration distribution; all values are integer nanoseconds.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Dist {
    Constant { ns: u64 },
    Uniform { min_ns: u64, max_ns: u64 },
    Exponential { mean_ns: u64 },
    LogNormal { median_ns: u64, sigma: f64 },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dist_is_kind_tagged_snake_case() {
        let d = Dist::LogNormal {
            median_ns: 10,
            sigma: 0.5,
        };
        let v = serde_json::to_value(&d).unwrap();
        assert_eq!(
            v,
            serde_json::json!({"kind":"log_normal","median_ns":10,"sigma":0.5})
        );
        assert_eq!(serde_json::from_value::<Dist>(v).unwrap(), d);
    }

    #[test]
    fn dist_rejects_unknown_fields() {
        let v = serde_json::json!({"kind":"constant","ns":5,"mean_ns":1});
        let e = serde_json::from_value::<Dist>(v).unwrap_err().to_string();
        assert!(e.contains("unknown field `mean_ns`"), "{e}");
    }
}
