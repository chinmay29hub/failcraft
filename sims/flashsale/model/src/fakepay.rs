//! D14: the fakepay provider as a state machine, with the same rules as `services/internal/fakepay`
//! (idempotent per key, 500s stored and replayed, key reuse rejected). It draws nothing itself:
//! the caller supplies the uniform draws, so the model keeps its own stream order and the
//! conformance harness can use Go's PCG (`conformance_draws`).

use failcraft_engine_core::rand_core::SeedableRng;
use failcraft_engine_core::{SampleNs, Xoshiro256PlusPlus, fnv1a64};
use failcraft_schema::Dist;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PayReq {
    pub order: u64,
    pub buyer: u32,
    pub amount: u64,
}

/// A payment's status. D15 adds `Pending` (202), `Authorized` (a delayed-capture success),
/// `Voided` (an authorization never captured) and `Refunded`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PayStatus {
    Captured,
    Declined,
    Failed,
    Pending,
    Authorized,
    Voided,
    Refunded,
}

/// What a caller sees. `error` carries fakepay.go's wire code (`card_declined`); a 500 has none.
/// `id` is the 1-based creation index, so replays of one key have equal replies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reply {
    pub code: u16,
    pub status: Option<PayStatus>,
    pub error: Option<&'static str>,
    pub id: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start {
    New,
    Replay(Reply),
    /// 409 `concurrent_request`.
    Conflict,
    /// 400 `idempotency_key_reuse`.
    Reuse,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Completion {
    Reply(Reply),
    /// The payment is captured but the connection dropped before the reply.
    NoResponse,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Draws {
    pub u_error: f64,
    pub u_decline: f64,
    pub u_unknown: f64,
    pub u_pending: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Probs {
    pub error: f64,
    pub decline: f64,
    pub unknown: f64,
    /// `pending.prob` (0 with pending off).
    pub pending: f64,
    /// Delayed capture (`capture_method: manual`): a success only authorizes.
    pub manual: bool,
}

const NONE: u32 = u32::MAX;

struct Entry {
    key: u32,
    req: PayReq,
    /// The stored reply (replayed as is) and the status now, which settles, captures, voids
    /// and refunds move; `None` while in flight.
    done: Option<(Reply, PayStatus)>,
}

/// Keyed by the caller's `u32` (the model's order id). Entries stay in creation order.
#[derive(Default)]
pub struct Provider {
    entries: Vec<Entry>,
    /// key -> index into `entries`, `NONE` when absent. ponytail: indexed by key, so memory is
    /// O(max key); the model's keys are dense order ids. A map if keys ever turn sparse.
    ix: Vec<u32>,
    inflight: u32,
}

impl Provider {
    pub fn new() -> Self {
        Self::default()
    }

    /// `new()` with room for `n` keys, so the model's hot path only grows amortized.
    pub fn with_capacity(n: usize) -> Self {
        Provider {
            entries: Vec::with_capacity(n),
            ix: Vec::with_capacity(n),
            inflight: 0,
        }
    }

    pub fn reset(&mut self) {
        self.entries.clear();
        self.ix.clear();
        self.inflight = 0;
    }

    fn find(&self, key: u32) -> Option<usize> {
        match self.ix.get(key as usize) {
            Some(&i) if i != NONE => Some(i as usize),
            _ => None,
        }
    }

    /// Whether `key` has an entry (in flight or done).
    pub fn contains(&self, key: u32) -> bool {
        self.find(key).is_some()
    }

    pub fn start(&mut self, key: u32, req: PayReq) -> Start {
        if let Some(i) = self.find(key) {
            let e = &self.entries[i];
            return match e.done {
                _ if e.req != req => Start::Reuse,
                None => Start::Conflict,
                Some((r, _)) => Start::Replay(r),
            };
        }
        if self.ix.len() <= key as usize {
            self.ix.resize(key as usize + 1, NONE);
        }
        self.ix[key as usize] = self.entries.len() as u32;
        self.entries.push(Entry {
            key,
            req,
            done: None,
        });
        self.inflight += 1;
        Start::New
    }

    /// Finishes an in-flight key, in fakepay.go's order: `u_error < error` is a stored 500, else
    /// `u_decline < decline` a 402, else `u_pending < pending` a 202 pending, else a 200 captured
    /// (authorized when `manual`), which is `NoResponse` when `u_unknown < unknown` (still
    /// stored). A key that is not in flight gets `NoResponse` and changes nothing.
    pub fn complete(&mut self, key: u32, d: Draws, p: Probs) -> Completion {
        let Some(i) = self.find(key).filter(|&i| self.entries[i].done.is_none()) else {
            return Completion::NoResponse;
        };
        let (code, status, error, unknown) = if d.u_error < p.error {
            (500, PayStatus::Failed, None, false)
        } else if d.u_decline < p.decline {
            (402, PayStatus::Declined, Some("card_declined"), false)
        } else if d.u_pending < p.pending {
            (202, PayStatus::Pending, None, false)
        } else if p.manual {
            (200, PayStatus::Authorized, None, d.u_unknown < p.unknown)
        } else {
            (200, PayStatus::Captured, None, d.u_unknown < p.unknown)
        };
        let r = Reply {
            code,
            status: Some(status),
            error,
            id: i as u32 + 1,
        };
        self.entries[i].done = Some((r, status));
        self.inflight -= 1;
        if unknown {
            Completion::NoResponse
        } else {
            Completion::Reply(r)
        }
    }

    /// Moves a finished key from `from` to `to`; any other state changes nothing (false). The
    /// stored reply stays as it was.
    pub fn transition(&mut self, key: u32, from: PayStatus, to: PayStatus) -> bool {
        let Some(i) = self.find(key) else {
            return false;
        };
        match &mut self.entries[i].done {
            Some((_, s)) if *s == from => {
                *s = to;
                true
            }
            _ => false,
        }
    }

    /// The merchant's capture of an authorization.
    pub fn capture(&mut self, key: u32) -> bool {
        self.transition(key, PayStatus::Authorized, PayStatus::Captured)
    }

    /// An authorization never captured voids itself.
    pub fn void(&mut self, key: u32) -> bool {
        self.transition(key, PayStatus::Authorized, PayStatus::Voided)
    }

    pub fn refund(&mut self, key: u32) -> bool {
        self.transition(key, PayStatus::Captured, PayStatus::Refunded)
    }

    /// The status now of a finished key.
    pub fn status(&self, key: u32) -> Option<PayStatus> {
        Some(self.entries[self.find(key)?].done?.1)
    }

    /// Finished payments in creation order with their status now, and the in-flight count.
    pub fn snapshot(&self) -> (Vec<(u32, PayStatus)>, u32) {
        let done = self
            .entries
            .iter()
            .filter_map(|e| Some((e.key, e.done?.1)))
            .collect();
        (done, self.inflight)
    }
}

/// A bit-exact port of Go's `math/rand/v2` PCG (128-bit LCG, DXSM output).
pub struct GoPcg {
    hi: u64,
    lo: u64,
}

impl GoPcg {
    const MUL: u128 = (2549297995355413924u128 << 64) | 4865540595714422341;
    const INC: u128 = (6364136223846793005u128 << 64) | 1442695040888963407;
    const CHEAP_MUL: u64 = 0xda94_2042_e4dd_58b5;

    pub fn new(seed1: u64, seed2: u64) -> Self {
        Self {
            hi: seed1,
            lo: seed2,
        }
    }

    pub fn next_u64(&mut self) -> u64 {
        let state = (u128::from(self.hi) << 64 | u128::from(self.lo))
            .wrapping_mul(Self::MUL)
            .wrapping_add(Self::INC);
        let (mut hi, lo) = ((state >> 64) as u64, state as u64);
        (self.hi, self.lo) = (hi, lo);
        hi ^= hi >> 32;
        hi = hi.wrapping_mul(Self::CHEAP_MUL);
        hi ^= hi >> 48;
        hi.wrapping_mul(lo | 1)
    }

    /// Go's `Float64`: 53 random bits over 2^53.
    pub fn go_float64(&mut self) -> f64 {
        ((self.next_u64() << 11) >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// The conformance harness's draws for one key, in Go's order: the latency (`constant` draws
/// nothing; any other kind seeds a Xoshiro from one `next_u64`), then `u1`, `u2`, `u3` and
/// `u_pending`. The uniforms match Go exactly for `constant` and `uniform` latencies.
pub fn conformance_draws(seed: u64, key: &str, latency: &Dist) -> (u64, Draws) {
    let mut pcg = GoPcg::new(seed, fnv1a64(key.as_bytes()));
    let ns = match latency {
        Dist::Constant { ns } => *ns,
        d => d.sample_ns(&mut Xoshiro256PlusPlus::seed_from_u64(pcg.next_u64())),
    };
    let (u_error, u_decline, u_unknown) = (pcg.go_float64(), pcg.go_float64(), pcg.go_float64());
    (
        ns,
        Draws {
            u_error,
            u_decline,
            u_unknown,
            u_pending: pcg.go_float64(),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn go_pcg_is_bit_exact() {
        let mut p = GoPcg::new(1, 2);
        assert_eq!(
            [p.next_u64(), p.next_u64(), p.next_u64()],
            [
                14192431797130687760,
                11371241257079532652,
                14470142590855381128
            ]
        );
        assert_eq!(fnv1a64(b"k1"), 629957523660743873);
        assert_eq!(GoPcg::new(1, 2).go_float64(), 0.6764556596678251);
    }

    #[test]
    fn replays_store_500s_and_reject_reuse() {
        let mut pv = Provider::new();
        let req = PayReq {
            order: 1,
            buyer: 0,
            amount: 100,
        };
        assert!(matches!(pv.start(7, req), Start::New));
        assert!(matches!(pv.start(7, req), Start::Conflict));
        let first = pv.complete(
            7,
            Draws {
                u_error: 0.0,
                u_decline: 1.0,
                u_unknown: 1.0,
                u_pending: 1.0,
            },
            Probs {
                error: 1.0,
                decline: 0.0,
                unknown: 0.0,
                pending: 0.0,
                manual: false,
            },
        );
        let Completion::Reply(r) = first else {
            panic!()
        };
        assert_eq!((r.code, r.status), (500, Some(PayStatus::Failed)));
        assert!(matches!(pv.start(7, req), Start::Replay(x) if x == r));
        assert!(matches!(
            pv.start(7, PayReq { amount: 200, ..req }),
            Start::Reuse
        ));
        assert_eq!(pv.snapshot(), (vec![(7, PayStatus::Failed)], 0));
    }

    #[test]
    fn decline_unknown_and_reset() {
        let mut pv = Provider::new();
        let req = PayReq {
            order: 1,
            buyer: 0,
            amount: 1,
        };
        let d = Draws {
            u_error: 0.5,
            u_decline: 0.5,
            u_unknown: 0.5,
            u_pending: 0.5,
        };
        let probs = |decline, unknown| Probs {
            error: 0.0,
            decline,
            unknown,
            pending: 0.0,
            manual: false,
        };
        pv.start(1, req);
        let Completion::Reply(r) = pv.complete(1, d, probs(1.0, 0.0)) else {
            panic!()
        };
        assert_eq!((r.code, r.error), (402, Some("card_declined")));
        pv.start(2, req);
        assert_eq!(pv.complete(2, d, probs(0.0, 1.0)), Completion::NoResponse);
        assert_eq!(pv.status(2), Some(PayStatus::Captured));
        assert_eq!(pv.complete(2, d, probs(0.0, 1.0)), Completion::NoResponse);
        pv.reset();
        assert_eq!((pv.status(1), pv.snapshot()), (None, (vec![], 0)));
    }

    #[test]
    fn pending_authorize_and_transitions_keep_the_stored_reply() {
        let mut pv = Provider::new();
        let req = PayReq {
            order: 1,
            buyer: 0,
            amount: 1,
        };
        let d = Draws {
            u_error: 0.5,
            u_decline: 0.5,
            u_unknown: 0.5,
            u_pending: 0.5,
        };
        let probs = |pending, manual, unknown| Probs {
            error: 0.0,
            decline: 0.0,
            unknown,
            pending,
            manual,
        };
        pv.start(1, req);
        let Completion::Reply(pending) = pv.complete(1, d, probs(1.0, false, 1.0)) else {
            panic!("a 202 always answers")
        };
        assert_eq!(
            (pending.code, pending.status),
            (202, Some(PayStatus::Pending))
        );
        assert!(pv.transition(1, PayStatus::Pending, PayStatus::Captured));
        assert!(!pv.capture(1)); // captured, not authorized
        assert!(pv.refund(1) && !pv.refund(1));
        assert_eq!(pv.status(1), Some(PayStatus::Refunded));
        assert_eq!(pv.start(1, req), Start::Replay(pending)); // the stored reply, as Go replays
        pv.start(2, req);
        assert_eq!(
            pv.complete(2, d, probs(0.0, true, 1.0)),
            Completion::NoResponse
        );
        assert_eq!(pv.status(2), Some(PayStatus::Authorized));
        assert!(pv.void(2) && !pv.capture(2));
        assert_eq!(pv.status(2), Some(PayStatus::Voided));
        assert!(pv.contains(2) && !pv.contains(3) && !pv.refund(3));
    }
}
