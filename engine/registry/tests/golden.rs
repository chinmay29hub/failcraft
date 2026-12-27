//! Cross-target determinism goldens: every case in `testdata/goldens/*.json`, any sim.
//! Regenerate with `make goldens`; if a hash changes, bump the engine version first.

use failcraft_registry::{ENGINE_VERSION, create_runner};
use failcraft_schema::{RunSummary, RunUpdate};
use serde_json::{Value, json};

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../testdata/goldens");

fn run(request: &Value) -> RunSummary {
    let mut r = create_runner(&request.to_string()).unwrap();
    let mut summary = None;
    while !r.is_done() {
        for u in r.step_updates(100_000) {
            if let RunUpdate::Done { summary: s } = u {
                summary = Some(s);
            }
        }
    }
    summary.expect("run ends with a done update")
}

#[test]
fn golden_cases_match() {
    let update = std::env::var("UPDATE_GOLDENS").is_ok_and(|v| v == "1");
    let mut paths: Vec<_> = std::fs::read_dir(DIR)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    paths.sort();
    assert!(!paths.is_empty(), "no golden files in {DIR}");
    for path in paths {
        let mut file: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        for case in file["cases"].as_array_mut().unwrap() {
            let name = format!("{}: {}", path.display(), case["name"].as_str().unwrap());
            let s = run(&case["request"]);
            let got = json!({
                "engine_version": ENGINE_VERSION,
                "result_hash": s.result_hash,
                "output_hash": s.output_hash,
                "events_processed": s.events_processed,
            });
            for (key, value) in got.as_object().unwrap() {
                if update {
                    case[key] = value.clone();
                } else {
                    assert_eq!(&case[key], value, "{name}: {key} (run `make goldens`?)");
                }
            }
        }
        if update {
            let mut out = serde_json::to_string_pretty(&file).unwrap();
            out.push('\n');
            std::fs::write(&path, out).unwrap();
        }
    }
}
