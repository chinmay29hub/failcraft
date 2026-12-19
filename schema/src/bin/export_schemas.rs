//! Writes (or with `--check`, verifies) the JSON Schema files in `schema/generated/`.

use std::{fs, path::Path, process::ExitCode};

use failcraft_schema::{
    DesignFile, EngineInfo, FlashSaleParams, FlashSaleSummary, Profile, RunFile, RunRequest,
    RunSummary, RunUpdate, ToyParams,
};
use schemars::{JsonSchema, schema_for};
use serde_json::Value;

/// Rebuild every object with keys inserted in sorted order, so output is byte-stable
/// regardless of serde_json's `preserve_order` feature.
fn sorted(v: Value) -> Value {
    match v {
        Value::Object(m) => {
            let mut entries: Vec<_> = m.into_iter().collect();
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            Value::Object(entries.into_iter().map(|(k, v)| (k, sorted(v))).collect())
        }
        Value::Array(a) => Value::Array(a.into_iter().map(sorted).collect()),
        v => v,
    }
}

fn render<T: JsonSchema>() -> String {
    let v = serde_json::to_value(schema_for!(T)).expect("schema serializes");
    let mut s = serde_json::to_string_pretty(&sorted(v)).expect("schema serializes");
    s.push('\n');
    s
}

fn main() -> ExitCode {
    let check = std::env::args().skip(1).any(|a| a == "--check");
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("generated");
    let files = [
        ("run-request.schema.json", render::<RunRequest>()),
        ("run-update.schema.json", render::<RunUpdate>()),
        ("run-summary.schema.json", render::<RunSummary>()),
        ("engine-info.schema.json", render::<EngineInfo>()),
        ("toy-params.schema.json", render::<ToyParams>()),
        ("flashsale-params.schema.json", render::<FlashSaleParams>()),
        (
            "flashsale-summary.schema.json",
            render::<FlashSaleSummary>(),
        ),
        ("run-file.schema.json", render::<RunFile>()),
        ("profile.schema.json", render::<Profile>()),
        ("design-file.schema.json", render::<DesignFile>()),
    ];
    let mut stale = Vec::new();
    for (name, body) in &files {
        let path = dir.join(name);
        if check {
            if fs::read_to_string(&path).ok().as_deref() != Some(body) {
                stale.push(*name);
            }
        } else {
            fs::create_dir_all(&dir).expect("create generated dir");
            fs::write(&path, body).unwrap_or_else(|e| panic!("write {}: {e}", path.display()));
        }
    }
    if stale.is_empty() {
        return ExitCode::SUCCESS;
    }
    eprintln!(
        "schema files out of date (run `make schema`): {}",
        stale.join(", ")
    );
    ExitCode::FAILURE
}
