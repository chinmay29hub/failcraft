//! `testdata/flashsale/catalogue.json` against the capability matrix: every modelled store
//! flavor is in the manifest with the same strategies, and every manifest flavor has a row.

mod common;

use std::collections::BTreeSet;

use common::*;
use failcraft_sim_flashsale::{CAPABILITIES, LB_CAPABILITIES};
use serde_json::Value;

const STORE_KINDS: [&str; 3] = ["distributed_sql", "nosql", "cache_kv"];

fn entries() -> Vec<Value> {
    testdata("flashsale/catalogue.json")["entries"]
        .as_array()
        .unwrap()
        .clone()
}

fn modelled(e: &Value) -> bool {
    ["default", "alternative", "model_only"].contains(&e["status"].as_str().unwrap())
        && !e["model"].is_null()
}

#[test]
fn manifest_flavors_match_capability_rows() {
    let manifest: BTreeSet<(String, String)> = entries()
        .iter()
        .filter(|e| modelled(e) && STORE_KINDS.contains(&e["kind"].as_str().unwrap()))
        .map(|e| {
            (
                e["kind"].as_str().unwrap().to_owned(),
                e["tech"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    let rows: BTreeSet<(String, String)> = CAPABILITIES
        .iter()
        .filter_map(|c| Some((c.kind_name().to_owned(), c.flavor_name()?.to_owned())))
        .filter(|(k, _)| STORE_KINDS.contains(&k.as_str()))
        .collect();
    assert_eq!(manifest, rows);
}

#[test]
fn manifest_strategies_match_capabilities() {
    for e in entries().iter().filter(|e| !e["strategies"].is_null()) {
        let (kind, tech) = (e["kind"].as_str().unwrap(), e["tech"].as_str().unwrap());
        let Some(row) = CAPABILITIES
            .iter()
            .find(|c| c.kind_name() == kind && c.flavor_name() == Some(tech))
        else {
            continue; // postgres variants (patroni, cloudnativepg) share the postgres row
        };
        let want: BTreeSet<&str> = e["strategies"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s.as_str().unwrap())
            .collect();
        let got: BTreeSet<&str> = row.strategies.iter().copied().collect();
        assert_eq!(want, got, "{kind}/{tech}");
    }
}

#[test]
fn manifest_load_balancers_have_capability_rows() {
    let techs: BTreeSet<String> = entries()
        .iter()
        .filter(|e| e["kind"] == "load_balancer" && e["status"] != "model_only")
        .map(|e| e["tech"].as_str().unwrap().to_owned())
        .collect();
    let rows: BTreeSet<String> = LB_CAPABILITIES
        .iter()
        .map(|r| format!("{:?}", r.0).to_lowercase())
        .collect();
    assert_eq!(techs, rows);
}

#[test]
fn default_tech_is_not_serialised() {
    let lb: failcraft_schema::BoxSpec = serde_json::from_value(
        serde_json::json!({"id":"lb","kind":"load_balancer","algorithm":"round_robin"}),
    )
    .unwrap();
    assert_eq!(
        serde_json::to_value(&lb).unwrap(),
        serde_json::json!({"id":"lb","kind":"load_balancer","algorithm":"round_robin"})
    );
}
