//! WASI binding of the Failcraft engine, run by the CLI through wazero: `failcraft-engine <cmd>`
//! reads the request on stdin and writes JSON on stdout. No clock, randomness or files.

use std::io::{Read, Write};
use std::process::ExitCode;

use failcraft_registry::{buyer_schedule, create_runner, engine_info, real_summary};
use failcraft_schema::RunUpdate;

/// Events stepped between output lines.
const STEP_EVENTS: u64 = 100_000;

fn dispatch(cmd: &str, input: &str, out: &mut dyn Write) -> Result<(), String> {
    let io = |e: std::io::Error| format!("write: {e}");
    match cmd {
        "info" => {
            let info =
                serde_json::to_string(&engine_info()).map_err(|e| format!("serialize: {e}"))?;
            writeln!(out, "{info}").map_err(io)
        }
        "validate" => create_runner(input).map(drop),
        "run" => {
            let mut runner = create_runner(input)?;
            while !runner.is_done() {
                for update in runner.step_updates(STEP_EVENTS) {
                    let line =
                        serde_json::to_string(&update).map_err(|e| format!("serialize: {e}"))?;
                    writeln!(out, "{line}").map_err(io)?;
                    if let RunUpdate::Error { message } = update {
                        return Err(message);
                    }
                }
            }
            Ok(())
        }
        "schedule" => writeln!(out, "{}", buyer_schedule(input)?).map_err(io),
        "real-summary" => writeln!(out, "{}", real_summary(input)?).map_err(io),
        _ => Err(format!(
            "unknown command {cmd}; expected info|validate|run|schedule|real-summary"
        )),
    }
}

fn main() -> ExitCode {
    let Some(cmd) = std::env::args().nth(1) else {
        eprintln!("usage: failcraft-engine <info|validate|run|schedule|real-summary>");
        return ExitCode::FAILURE;
    };
    let mut input = String::new();
    let result = std::io::stdin()
        .read_to_string(&mut input)
        .map_err(|e| format!("read stdin: {e}"))
        .and_then(|_| dispatch(&cmd, &input, &mut std::io::stdout().lock()));
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use failcraft_schema::{EngineInfo, RunUpdate};

    fn toy_case() -> serde_json::Value {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../testdata/goldens/toy-single-queue.json"
        );
        let file: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        file["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "seed42-l800-m1000-10s")
            .unwrap()
            .clone()
    }

    fn run(cmd: &str, input: &str) -> Result<String, String> {
        let mut out = Vec::new();
        dispatch(cmd, input, &mut out)?;
        Ok(String::from_utf8(out).unwrap())
    }

    #[test]
    fn info_reports_registry() {
        let info: EngineInfo = serde_json::from_str(&run("info", "").unwrap()).unwrap();
        assert_eq!(info.protocol_version, 1);
        assert!(info.sims.iter().any(|s| s == "flashsale"));
    }

    #[test]
    fn run_streams_updates_ending_in_done() {
        let case = toy_case();
        let out = run("run", &case["request"].to_string()).unwrap();
        let updates: Vec<RunUpdate> = out
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        let Some(RunUpdate::Done { summary }) = updates.last() else {
            panic!("last update is not done: {out}");
        };
        assert_eq!(summary.result_hash, case["result_hash"]);
        assert_eq!(
            updates
                .iter()
                .filter(|u| matches!(u, RunUpdate::Done { .. }))
                .count(),
            1
        );
        assert!(updates.len() > 1);
    }

    #[test]
    fn validate_is_silent() {
        assert_eq!(
            run("validate", &toy_case()["request"].to_string()).unwrap(),
            ""
        );
    }

    #[test]
    fn errors_are_messages() {
        assert!(
            run("run", "{not json")
                .unwrap_err()
                .starts_with("invalid request")
        );
        assert_eq!(
            run("bogus", "").unwrap_err(),
            "unknown command bogus; expected info|validate|run|schedule|real-summary"
        );
    }

    #[test]
    fn toy_has_no_real_mode() {
        assert_eq!(
            run("schedule", &toy_case()["request"].to_string()).unwrap_err(),
            "sim toy.single-queue has no real mode"
        );
    }
}
