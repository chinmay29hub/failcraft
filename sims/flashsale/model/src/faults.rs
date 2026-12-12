//! D21: scenario faults, the P2b subset. A `failover` at `at_ms` hits every box that plays the
//! fault's target role; validation admits only `cache_kv` stores with async replication.

use failcraft_engine_core::{Ctx, SimTime};
use failcraft_schema::FaultKind;

use crate::model::{Event, FlashSale};
use crate::validate::FaultTopo;

/// One `FaultFire` per fault at its time. A fault after the run end never fires: the engine
/// stops at `duration_ms` first.
pub(crate) fn schedule(ctx: &mut Ctx<Event>, faults: &[FaultTopo]) {
    // ponytail: `FaultFire.ix` is a u16, so faults past the 65 536th are dropped; add a
    // validation cap if share links ever carry that many.
    for (ix, f) in faults.iter().enumerate().take(usize::from(u16::MAX) + 1) {
        let ix = ix as u16;
        ctx.schedule_at(SimTime(f.at_ns), Event::FaultFire { ix });
    }
}

impl FlashSale {
    /// Fault `ix` hits each of its stores.
    pub(crate) fn fire_fault(&mut self, ctx: &mut Ctx<Event>, ix: usize) {
        match self.topo.faults[ix].kind {
            FaultKind::Failover {} => {
                for j in 0..self.topo.faults[ix].stores.len() {
                    let kv = self.topo.faults[ix].stores[j];
                    self.kv_failover(ctx, kv);
                }
            }
        }
    }
}
