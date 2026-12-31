//! The sim table: every simulation this engine can run and how to build it from a request.
//! Target-agnostic, so every binding (wasm and WASI) shares one list.

use failcraft_engine_core::{DynRunner, EngineOptions};
use failcraft_schema::{
    EngineInfo, EngineKind, PROTOCOL_VERSION, RealRunInput, RunRequest, SCHEMA_VERSION,
};

/// Engine version stamped on every `RunSummary` and reported by `engine_info`. It is the
/// workspace version, which every engine crate (`failcraft-engine-wasm` included) inherits.
pub const ENGINE_VERSION: &str = env!("CARGO_PKG_VERSION");

type Build = fn(&RunRequest, EngineOptions) -> Result<Box<dyn DynRunner>, String>;

/// One row per sim: its ID and constructor. Add new sims here only.
const SIMS: &[(&str, Build)] = &[
    (failcraft_sim_toy::SIM_ID, |req, opts| {
        Ok(Box::new(failcraft_sim_toy::build(
            req,
            opts,
            ENGINE_VERSION,
        )?))
    }),
    (failcraft_sim_flashsale::SIM_ID, |req, opts| {
        Ok(match req.engine {
            EngineKind::Exact => {
                Box::new(failcraft_sim_flashsale::build(req, opts, ENGINE_VERSION)?)
            }
            EngineKind::Flow => Box::new(failcraft_sim_flashsale::build_flow(
                req,
                opts,
                ENGINE_VERSION,
            )?),
        })
    }),
];

/// IDs of every sim in the table.
pub fn sims() -> Vec<&'static str> {
    SIMS.iter().map(|(id, _)| *id).collect()
}

/// What this build is: the single builder for the wasm and WASI bindings.
pub fn engine_info() -> EngineInfo {
    EngineInfo {
        engine_version: ENGINE_VERSION.to_string(),
        schema_version: SCHEMA_VERSION,
        protocol_version: PROTOCOL_VERSION,
        sims: sims().into_iter().map(String::from).collect(),
    }
}

/// A sim in the table without real mode, or one not in the table.
fn no_real_mode(sim: &str) -> String {
    if sims().contains(&sim) {
        format!("sim {sim} has no real mode")
    } else {
        format!("unknown sim: {sim}")
    }
}

/// Real mode runs the exact engine's buyers; a flow request has none (ruling P5-5).
fn exact_only(engine: EngineKind) -> Result<(), String> {
    match engine {
        EngineKind::Exact => Ok(()),
        EngineKind::Flow => Err("real mode needs engine \"exact\"".into()),
    }
}

/// The real-mode buyer schedule (JSON `BuyerSchedule`) for a `RunRequest`, validated in the
/// same order as `create_runner`, cut at the run end.
pub fn buyer_schedule(request_json: &str) -> Result<String, String> {
    let req: RunRequest =
        serde_json::from_str(request_json).map_err(|e| format!("invalid request: {e}"))?;
    EngineOptions::from_request(&req)?;
    if req.sim != failcraft_sim_flashsale::SIM_ID {
        return Err(no_real_mode(&req.sim));
    }
    exact_only(req.engine)?;
    let (params, _) = failcraft_sim_flashsale::parse_and_validate(&req)?;
    // The wire schedule stops at duration_ms: a drain is model-only.
    let schedule =
        failcraft_sim_flashsale::real::schedule(&params, req.seed, req.duration_ms * 1_000_000);
    serde_json::to_string(&schedule).map_err(|e| format!("serialize: {e}"))
}

/// Judges a real run (JSON `RealRunInput`); returns a JSON `RunSummary`.
pub fn real_summary(input_json: &str) -> Result<String, String> {
    let input: RealRunInput =
        serde_json::from_str(input_json).map_err(|e| format!("invalid input: {e}"))?;
    if input.request.sim != failcraft_sim_flashsale::SIM_ID {
        return Err(no_real_mode(&input.request.sim));
    }
    exact_only(input.request.engine)?;
    let summary = failcraft_sim_flashsale::real::real_summary(&input, ENGINE_VERSION)?;
    serde_json::to_string(&summary).map_err(|e| format!("serialize: {e}"))
}

/// Parses a `RunRequest`, validates its options once (`EngineOptions::from_request`, so every
/// sim gets the same checks and none repeats them), then builds the runner for its sim.
/// Never panics.
pub fn create_runner(request_json: &str) -> Result<Box<dyn DynRunner>, String> {
    let req: RunRequest =
        serde_json::from_str(request_json).map_err(|e| format!("invalid request: {e}"))?;
    let opts = EngineOptions::from_request(&req)?;
    let (_, build) = SIMS
        .iter()
        .find(|(id, _)| *id == req.sim)
        .ok_or_else(|| format!("unknown sim: {}", req.sim))?;
    build(&req, opts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use failcraft_schema::RunUpdate;

    const VALID: &str = r#"{"schema_version":1,"sim":"toy.single-queue","engine":"exact","seed":"000000000000002a","duration_ms":100,"params":{"arrival_rate_per_s":800,"service_rate_per_s":1000}}"#;

    /// The request of the first exact-engine golden case for sim `id`, across
    /// `testdata/goldens/*.json` (flow goldens sort first and are not real-mode input).
    fn golden_request(id: &str) -> serde_json::Value {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../testdata/goldens");
        let mut paths: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .collect();
        paths.sort();
        for p in paths {
            let file: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap();
            if let Some(c) = file["cases"]
                .as_array()
                .unwrap()
                .iter()
                .find(|c| c["request"]["sim"] == id && c["request"]["engine"] == "exact")
            {
                return c["request"].clone();
            }
        }
        panic!("{id}: no golden case");
    }

    #[test]
    fn every_sim_in_the_table_builds() {
        for id in sims() {
            let mut req = golden_request(id);
            req["duration_ms"] = 1000.into();
            let mut r = create_runner(&req.to_string()).unwrap();
            let mut last = None;
            while !r.is_done() {
                last = r.step_updates(100_000).pop();
            }
            assert!(matches!(last, Some(RunUpdate::Done { .. })), "{id}");
            assert!(r.step_updates(10).is_empty(), "{id}: no updates after done");
        }
    }

    #[test]
    fn flashsale_runs_on_both_engines() {
        let presets = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../testdata/goldens/flashsale-presets.json"
        );
        let file: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(presets).unwrap()).unwrap();
        let mut req = file["cases"][0]["request"].clone();
        req["engine"] = "flow".into();
        req["duration_ms"] = 1000.into();
        let mut r = create_runner(&req.to_string()).unwrap();
        let mut last = None;
        while !r.is_done() {
            last = r.step_updates(100_000).pop();
        }
        assert!(matches!(last, Some(RunUpdate::Done { .. })));
    }

    #[test]
    fn flow_engine_is_flashsale_only() {
        let mut req = golden_request("toy.single-queue");
        req["engine"] = "flow".into();
        assert_eq!(
            create_runner(&req.to_string()).err().unwrap(),
            "engine must be \"exact\" for this sim"
        );
    }

    #[test]
    fn real_mode_needs_exact() {
        let mut req = golden_request("flashsale");
        req["engine"] = "flow".into();
        let want = "real mode needs engine \"exact\"";
        assert_eq!(buyer_schedule(&req.to_string()).unwrap_err(), want);
        let input = serde_json::json!({
            "request": req, "duration_ns": 0, "buckets": [], "ledger": [],
            "db": {"skus": [], "orders": []}, "payments": []
        });
        assert_eq!(real_summary(&input.to_string()).unwrap_err(), want);
    }

    #[test]
    fn real_mode_is_flashsale_only() {
        let toy = golden_request("toy.single-queue").to_string();
        assert_eq!(
            buyer_schedule(&toy).unwrap_err(),
            "sim toy.single-queue has no real mode"
        );
        let unknown = toy.replace("toy.single-queue", "nope");
        assert_eq!(buyer_schedule(&unknown).unwrap_err(), "unknown sim: nope");
        assert!(
            buyer_schedule("{x")
                .unwrap_err()
                .starts_with("invalid request: ")
        );
        let flash = golden_request("flashsale").to_string();
        let sched: failcraft_schema::BuyerSchedule =
            serde_json::from_str(&buyer_schedule(&flash).unwrap()).unwrap();
        assert!(!sched.plans.is_empty());
        assert!(
            real_summary("{x")
                .unwrap_err()
                .starts_with("invalid input: ")
        );
    }

    #[test]
    fn sims_lists_flashsale() {
        assert!(sims().contains(&"flashsale"));
    }

    #[test]
    fn flashsale_errors_name_the_box() {
        let mut req = golden_request("flashsale");
        req["params"]["design"]["boxes"][2]["replicas"] = 0.into();
        assert_eq!(
            create_runner(&req.to_string()).err().unwrap(),
            "checkout: replicas must be > 0"
        );
    }

    #[test]
    fn options_are_validated_before_any_sim_builds() {
        let err = |s: &str| create_runner(s).err().unwrap();
        assert_eq!(
            err(&VALID.replacen('{', r#"{"options":{"bucket_ms":0},"#, 1)),
            "options.bucket_ms must be > 0"
        );
        assert!(
            err(&VALID.replace(r#""schema_version":1"#, r#""schema_version":2"#))
                .starts_with("unsupported schema_version 2")
        );
    }

    #[test]
    fn errors_are_specific() {
        let err = |s: &str| create_runner(s).err().unwrap();
        assert!(err("{not json").starts_with("invalid request: "));
        assert_eq!(
            err(&VALID.replace("toy.single-queue", "nope")),
            "unknown sim: nope"
        );
        let extra = err(&VALID.replace(r#""duration_ms""#, r#""bogus":1,"duration_ms""#));
        assert!(
            extra.starts_with("invalid request: unknown field `bogus`"),
            "{extra}"
        );
    }
}
