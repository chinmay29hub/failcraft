//! The sim table: every simulation this engine can run and how to build it from a request.
//! Target-agnostic, so every binding (wasm now, WASI later) shares one list.

use failcraft_engine_core::{DynRunner, EngineOptions};
use failcraft_schema::RunRequest;

/// Engine version stamped on every `RunSummary` and reported by `engine_info`. It is the
/// workspace version, which every engine crate (`failcraft-engine-wasm` included) inherits.
pub const ENGINE_VERSION: &str = env!("CARGO_PKG_VERSION");

type Build = fn(&RunRequest, EngineOptions) -> Result<Box<dyn DynRunner>, String>;

/// One row per sim: its ID and constructor. Add new sims here only.
const SIMS: &[(&str, Build)] = &[(failcraft_sim_toy::SIM_ID, |req, opts| {
    Ok(Box::new(failcraft_sim_toy::build(
        req,
        opts,
        ENGINE_VERSION,
    )?))
})];

/// IDs of every sim in the table.
pub fn sims() -> Vec<&'static str> {
    SIMS.iter().map(|(id, _)| *id).collect()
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

    #[test]
    fn every_sim_in_the_table_builds() {
        for id in sims() {
            let mut r = create_runner(&VALID.replace("toy.single-queue", id)).unwrap();
            let mut last = None;
            while !r.is_done() {
                last = r.step_updates(100_000).pop();
            }
            assert!(matches!(last, Some(RunUpdate::Done { .. })), "{id}");
            assert!(r.step_updates(10).is_empty(), "{id}: no updates after done");
        }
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
