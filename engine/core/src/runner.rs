//! Type-erased driving of an `Engine`, for the wasm/worker layer.

use crate::{Engine, Model, StepOutcome};
use failcraft_schema::RunUpdate;

pub trait DynRunner {
    /// Steps up to `max_events`, returning the updates to publish.
    fn step_updates(&mut self, max_events: u64) -> Vec<RunUpdate>;
    fn is_done(&self) -> bool;
    /// Token frames recorded since the last call (empty when none are pending).
    fn take_frames(&mut self) -> Vec<u8> {
        Vec::new()
    }
}

impl<M: Model> DynRunner for Engine<M> {
    fn step_updates(&mut self, max_events: u64) -> Vec<RunUpdate> {
        if self.done_emitted {
            return Vec::new();
        }
        let outcome = self.step(max_events);
        let mut out = vec![RunUpdate::Progress {
            now_ns: self.now().as_ns(),
            events_processed: self.events_processed(),
        }];
        let buckets = self.take_buckets();
        if !buckets.is_empty() {
            out.push(RunUpdate::Metrics { buckets });
        }
        if matches!(outcome, StepOutcome::Finished { .. }) {
            self.done_emitted = true;
            out.push(RunUpdate::Done {
                summary: self.summary(),
            });
        }
        out
    }

    fn is_done(&self) -> bool {
        self.done_emitted
    }

    fn take_frames(&mut self) -> Vec<u8> {
        self.take_tokens()
    }
}
