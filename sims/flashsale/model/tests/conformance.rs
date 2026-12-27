//! Replays `testdata/conformance/flashsale.json`. P6 real mode reuses the same file.

mod common;

use common::{request, run, set, summary, testdata};
use failcraft_schema::CheckId;
use serde_json::Value;

fn text<'a>(case: &'a Value, root: &'a Value, key: &str) -> &'a str {
    case.get(key).unwrap_or(&root[key]).as_str().unwrap()
}

fn run_conformance(path: &str) {
    let root = testdata(path);
    assert_eq!(root["version"], 1);
    let cases = root["cases"].as_array().unwrap();
    assert!(!cases.is_empty());
    let mut errs = Vec::new();
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let mut design = testdata(case["preset"].as_str().unwrap());
        for (ptr, v) in case["patch"].as_object().unwrap() {
            set(&mut design, ptr, v.clone());
        }
        let scenario = testdata(text(case, &root, "scenario"));
        let duration = case.get("duration_ms").unwrap_or(&root["duration_ms"]);
        let r = run(&request(
            design,
            scenario,
            text(case, &root, "seed"),
            duration.as_u64().unwrap(),
        ));
        let s = summary(&r);
        let expect = &case["expect"];
        for (id, want) in expect["checks"].as_object().unwrap() {
            let id: CheckId = serde_json::from_value(Value::from(id.as_str())).unwrap();
            let c = s.checks.iter().find(|c| c.id == id).unwrap();
            let got = serde_json::to_value(c.status).unwrap();
            if &got != want {
                errs.push(format!(
                    "{name}: {id:?} got {got} want {want} (value {})",
                    c.value
                ));
            }
        }
        for id in expect["counters_gt0"].as_array().into_iter().flatten() {
            let id = id.as_str().unwrap();
            if r.counters.get(id).copied().unwrap_or(0) == 0 {
                errs.push(format!("{name}: counter {id} is 0"));
            }
        }
        if expect["lost_update_witnesses"] == true {
            let oversold = s.checks.iter().find(|c| c.id == CheckId::Oversold).unwrap();
            if oversold.witnesses.is_empty() {
                errs.push(format!("{name}: no lost-update witness"));
            }
        }
    }
    assert!(errs.is_empty(), "{path} failures:\n{}", errs.join("\n"));
}

#[test]
fn conformance_vectors_hold() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../testdata/conformance");
    let mut paths: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("flashsale") && n.ends_with(".json"))
        })
        .collect();
    paths.sort();
    assert!(!paths.is_empty(), "no flashsale conformance files in {dir}");
    for path in paths {
        let name = path.file_name().unwrap().to_str().unwrap();
        run_conformance(&format!("conformance/{name}"));
    }
}
