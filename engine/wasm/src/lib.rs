//! wasm-bindgen surface of the Failcraft engine. Every fallible path returns an error (a thrown
//! JS `Error`); nothing here panics on bad input. A panic is a bug: it aborts as a
//! `WebAssembly.RuntimeError` trap, and its message is kept for `take_last_panic`.

use failcraft_engine_core::DynRunner;
use failcraft_registry::create_runner;
use std::cell::RefCell;
use wasm_bindgen::prelude::*;

thread_local! {
    static LAST_PANIC: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Runs when the module is instantiated: records every panic message, then defers to the
/// previous hook.
#[wasm_bindgen(start)]
fn start() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let message = info.to_string();
        LAST_PANIC.with(|p| {
            if let Ok(mut p) = p.try_borrow_mut() {
                *p = Some(message);
            }
        });
        previous(info);
    }));
}

/// The message of the last Rust panic, if any (reading clears it). Call it after a trap.
#[wasm_bindgen]
pub fn take_last_panic() -> Option<String> {
    LAST_PANIC.with(|p| p.try_borrow_mut().ok()?.take())
}

/// JSON `EngineInfo` describing this build.
#[wasm_bindgen]
pub fn engine_info() -> String {
    serde_json::to_string(&failcraft_registry::engine_info())
        .unwrap_or_else(|e| format!("{{\"error\":\"{e}\"}}"))
}

#[wasm_bindgen]
pub struct Runner {
    inner: Box<dyn DynRunner>,
}

#[wasm_bindgen]
impl Runner {
    /// Throws an `Error` if the request is invalid or names an unknown sim.
    #[wasm_bindgen(constructor)]
    pub fn new(request_json: &str) -> Result<Runner, JsError> {
        let inner = create_runner(request_json).map_err(|e| JsError::new(&e))?;
        Ok(Runner { inner })
    }

    /// Steps up to `max_events` events; returns a JSON array of `RunUpdate`.
    pub fn step(&mut self, max_events: u32) -> String {
        let updates = self.inner.step_updates(u64::from(max_events));
        serde_json::to_string(&updates).unwrap_or_else(|e| {
            serde_json::json!([{ "type": "error", "message": format!("serialize: {e}") }])
                .to_string()
        })
    }

    pub fn is_done(&self) -> bool {
        self.inner.is_done()
    }

    /// Token frames recorded since the last call (frames buffer v1), as a fresh `Uint8Array`;
    /// empty when none are pending.
    pub fn take_frames(&mut self) -> Vec<u8> {
        self.inner.take_frames()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use failcraft_registry::{ENGINE_VERSION, sims};
    use failcraft_schema::{EngineInfo, PROTOCOL_VERSION};

    #[test]
    fn engine_version_is_this_crate_version() {
        // Engine assets live under /engine/<engine_version>/, named after this crate's version.
        assert_eq!(ENGINE_VERSION, env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn engine_info_reports_versions_and_sims() {
        let info: EngineInfo = serde_json::from_str(&engine_info()).unwrap();
        assert_eq!(info.protocol_version, PROTOCOL_VERSION);
        assert_eq!(info.sims, sims());
    }

    #[test]
    fn panic_message_is_kept_for_js() {
        start();
        let _ = std::panic::catch_unwind(|| panic!("boom 42"));
        assert!(take_last_panic().is_some_and(|m| m.contains("boom 42")));
        assert_eq!(take_last_panic(), None);
    }
}
