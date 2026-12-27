//! The design file (spec §8.5): a whole workspace document on disk.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::RunRequest;

/// A design on disk (spec §8.5): the whole workspace document, so it is also the share link's
/// "export file" fallback. A CLI design file (a bare `Design`) is accepted on import too.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct DesignFile {
    pub schema_version: u32,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    pub request: RunRequest,
    pub layout: BTreeMap<String, LayoutPoint>,
}

/// A box position on the canvas.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct LayoutPoint {
    pub x: f64,
    pub y: f64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn design_file_round_trips() {
        let v = json!({"schema_version":1,"name":"mine","preset":"01-naive-rmw",
            "request":{"schema_version":1,"sim":"toy.single-queue","engine":"exact",
                "seed":"000000000000002a","duration_ms":1000,"params":{},
                "options":{"bucket_ms":100,"max_events":50000000}},
            "layout":{"lb":{"x":10.5,"y":-3.0}}});
        let f: DesignFile = serde_json::from_value(v.clone()).unwrap();
        assert_eq!(serde_json::to_value(&f).unwrap(), v);
        let mut no_preset = v.clone();
        no_preset.as_object_mut().unwrap().remove("preset");
        let g: DesignFile = serde_json::from_value(no_preset.clone()).unwrap();
        assert_eq!(serde_json::to_value(&g).unwrap(), no_preset); // None is omitted
    }

    #[test]
    fn design_file_rejects_unknown_fields() {
        let ok = json!({"schema_version":1,"name":"mine",
            "request":{"schema_version":1,"sim":"toy.single-queue","engine":"exact",
                "seed":"000000000000002a","duration_ms":1000,"params":{}},
            "layout":{"lb":{"x":1,"y":2}}});
        let mut top = ok.clone();
        top["extra"] = json!(1);
        let e = serde_json::from_value::<DesignFile>(top)
            .unwrap_err()
            .to_string();
        assert!(e.contains("unknown field `extra`"), "{e}");
        let mut pt = ok.clone();
        pt["layout"]["lb"]["z"] = json!(3);
        let e = serde_json::from_value::<DesignFile>(pt)
            .unwrap_err()
            .to_string();
        assert!(e.contains("unknown field `z`"), "{e}");
    }

    #[test]
    fn design_file_schema_is_strict() {
        let s = serde_json::to_value(schemars::schema_for!(DesignFile)).unwrap();
        assert_eq!(s["additionalProperties"], false);
        for k in ["schema_version", "name", "request", "layout"] {
            assert!(s["required"].as_array().unwrap().contains(&json!(k)), "{k}");
        }
    }
}
