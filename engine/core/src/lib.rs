//! Deterministic engine core: integer time, hashing, RNG streams, distributions, metrics,
//! the event scheduler and the type-erased runner.

mod dist;
mod engine;
mod hash;
mod metrics;
mod rng;
mod runner;
mod time;
mod tokens;

pub use dist::SampleNs;
pub use engine::{Ctx, Engine, EngineOptions, MAX_BUCKETS, Model, StepOutcome, Traceable};
pub use hash::{TraceHasher, fnv1a64, splitmix64};
pub use metrics::{CounterId, GaugeId, HistId, Metrics, metric_id};
pub use rand_xoshiro::{Xoshiro256PlusPlus, rand_core};
pub use rng::{RngStreams, unit_f64};
pub use runner::DynRunner;
pub use time::SimTime;
pub use tokens::{FRAMES_MAGIC, MAX_TOKEN_RECORDS, TOKEN_POPULATION_CAP, TokenStatus, Tokens};
