//! Replays `testdata/conformance/flashsale.json`. P6 real mode reuses the same file.

mod common;

use common::{request, run, set, summary, testdata};
use failcraft_schema::CheckId;
use serde_json::Value;

fn text<'a>(case: &'a Value, root: &'a Value, key: &str) -> &'a str {
    case.get(key).unwrap_or(&root[key]).as_str().unwrap()
}

#[test]
fn conformance_vectors_hold() {
    let root = testdata("conformance/flashsale.json");
    assert_eq!(root["version"], 1);
    let cases = root["cases"].as_array().unwrap();
    assert!(!cases.is_empty());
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
            assert_eq!(&got, want, "{name}: {id:?} (value {})", c.value);
        }
        for id in expect["counters_gt0"].as_array().into_iter().flatten() {
            let id = id.as_str().unwrap();
            assert!(
                r.counters.get(id).copied().unwrap_or(0) > 0,
                "{name}: counter {id} is 0"
            );
        }
        if expect["lost_update_witnesses"] == true {
            let oversold = s.checks.iter().find(|c| c.id == CheckId::Oversold).unwrap();
            assert!(
                !oversold.witnesses.is_empty(),
                "{name}: no lost-update witness"
            );
        }
    }
}
