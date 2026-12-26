//! The payment call and what it settles into (F9, D15). Each admitted attempt spreads over the
//! latency probes `L_j` against `deadline = min(timeout_ms, payment_window_ms)`, handling D15
//! stored 500s, 429 rate limits, unknown-outcome retries, delayed capture + auto-void, pending
//! settlements via webhooks or status-check polling, late authorizations + refunds, and
//! ReservationExpiry interaction.

use std::collections::{BTreeMap, BTreeSet};

use failcraft_engine_flow::dist::{PROBES, probe_u, quantile_s};
use failcraft_engine_flow::series::DelayLine;
use failcraft_schema::{
    Capture, PaymentConfig, PendingMode, ReservationExpiryConfig, RetryPolicy, Webhooks,
};

use super::async_sql::{ExpirySql, ExpiryStep, PaymentSettlement, PaymentSettlementKey, Settled};
use super::payment_expiry::PendingExpiry;
use super::{client, faults::Timeline};
use crate::entities::Outcome;
use crate::validate::Topology;

/// Probe stage (F3) of the payment latency; the client uses 0–2, the server 3–5.
pub(crate) const PAY: usize = 6;

/// DelayLine channels:
/// 0: confirmed, 1: early_confirmed, 2: restored,
/// 3: pay_captured, 4: pay_failed, 5: pay_timed_out, 6: pay_errors,
/// 7: rate_limited, 8: unknown, 9: pending, 10: refunded, 11: replays, 12: webhooks,
/// 13: late_cap_delta, 14: late_captured, 15: pre_win_cap, 16: post_win_cap, 17: expire_enter.
const CH_CONFIRMED: usize = 0;
const CH_EARLY: usize = 1;
const CH_RESTORED: usize = 2;
const CH_PAY_CAP: usize = 3;
const CH_PAY_FAIL: usize = 4;
const CH_PAY_TO: usize = 5;
const CH_PAY_ERR: usize = 6;
const CH_RL: usize = 7;
const CH_UNKNOWN: usize = 8;
const CH_PENDING: usize = 9;
const CH_REFUNDED: usize = 10;
const CH_REPLAY: usize = 11;
const CH_WEBHOOK: usize = 12;
const CH_LATE_DELTA: usize = 13;
const CH_LATE_CAP: usize = 14;
const CH_PRE_WIN: usize = 15;
const CH_POST_WIN: usize = 16;
const CH_EXP_ENTER: usize = 17;
const CH_PENDING_ACK: usize = 18;
const CH_PENDING_SETTLE: usize = 19;
const CH_LATE_AUTHORIZATION: usize = 20;
/// A retry call after an outage or interrupted reply (no provider counter of its own).
const CH_RETRY: usize = 21;
const CHANNELS: usize = 22;

/// The payment outcomes due in one tick (masses).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct PaymentDue {
    /// Order confirmations due now (sync capture/auth, replay, or async webhook/status check).
    pub confirmed: f64,
    /// The early share (F5) of `confirmed`.
    pub early_confirmed: f64,
    /// Order restores due now (decline, exhausted 500/429, timeout, or async decline).
    pub restored: f64,
    /// Provider `CAPTURED` counter delta due now.
    pub pay_captured: f64,
    /// Provider `FAILED` counter delta due now.
    pub pay_failed: f64,
    /// Caller `PAY_TIMEOUT` counter delta due now.
    pub pay_timed_out: f64,
    /// Provider `PAY_ERROR` (stored 500) counter delta due now.
    pub pay_errors: f64,
    /// Provider `RATE_LIMITED` (429) counter delta due now.
    pub rate_limited: f64,
    /// Provider `UNKNOWN` counter delta due now.
    pub unknown: f64,
    /// Provider `PENDING` counter delta due now.
    pub pending: f64,
    /// Provider `REFUNDED` counter delta due now.
    pub refunded: f64,
    /// Provider `REPLAY` counter delta due now.
    pub replays: f64,
    /// `webhooks_total` counter delta due now.
    pub webhooks: f64,
    /// Unrefunded capture-vs-order mismatch delta due now (`facts.late_captures`).
    pub late_cap_delta: f64,
    /// A capture after the deadline, on an order already being restored.
    pub late_captured: f64,
    /// Stock units freed by ReservationExpiry this tick.
    pub expired: f64,
    /// DB commit count (0 or 1) from ReservationExpiry sweep this tick.
    pub expiry_txn: f64,
    pub worker_acked: f64,
    pub worker_captured_restore: f64,
    pub system_confirmed: f64,
    pub system_restored: f64,
    /// Retry calls the provider never saw as replays: after an outage or a lost reply.
    pub outage_retries: f64,
}

#[derive(Clone, Copy)]
struct ExpiryCfg {
    interval_ticks: usize,
    batch: f64,
    window_s: f64,
}

#[derive(Clone, Copy)]
struct RateLimitState {
    rate_per_s: f64,
    cap: f64,
    tokens: f64,
    refill: f64,
}

#[derive(Clone, Copy)]
struct WebhookCfg {
    delay: [f64; PROBES],
    dup: f64,
    late_auth_prob: f64,
    late_auth_delay: [f64; PROBES],
}

#[derive(Clone, Copy)]
struct PendingCfg {
    prob: f64,
    settle: [f64; PROBES],
    settle_fail: f64,
    first_after_s: f64,
    interval_s: f64,
    max_checks: u32,
}

#[derive(Default)]
struct WorkerReply {
    settlement: Settled,
    replayed_confirmation: f64,
    captured: f64,
    failed: f64,
    rate_rejected: f64,
    cancelled_capture: f64,
    cancelled_terminal: f64,
    timed_out: f64,
    late: f64,
    late_captured: f64,
    pending_ack: f64,
    pending_outcome: Settled,
    late_authorization: f64,
}

#[derive(Default)]
struct ActiveCall {
    remaining: f64,
    captured: f64,
    failed: f64,
    claimed: Settled,
    cancelled: f64,
}

pub(super) type WorkerDelivery = (usize, usize); // caller start, order creation

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct AuthorizationKey {
    delivery: WorkerDelivery,
    authorized: usize,
    reply: Option<usize>,
    finish: usize,
    captures: bool,
}

impl AuthorizationKey {
    pub(super) fn created(self) -> usize {
        self.delivery.1
    }

    fn confirmation(self, mass: f64, early: f64) -> PaymentSettlement {
        PaymentSettlement {
            key: PaymentSettlementKey::Authorization(self),
            orders: Settled {
                confirmed: mass,
                early,
                authorized: mass,
                ..Settled::default()
            },
        }
    }
}

#[derive(Default)]
struct Authorization {
    mass: f64,
    early: f64,
    settling: f64,
    committed: f64,
    cancelled: f64,
    finished: bool,
}

#[derive(Default)]
struct RateRetry {
    mass: f64,
    early: f64,
    cancelled: f64,
}

#[derive(Default)]
struct WebhookRefund {
    last_delivery: usize,
    // A webhook can refund a restore in progress. Reconciliation needs a committed cancellation.
    cancelled: f64,
    committed: f64,
    captured: f64,
    late_available: f64,
}

impl WebhookRefund {
    fn refund(&mut self, mass: f64) {
        self.cancelled = (self.cancelled - mass).max(0.0);
        self.committed = (self.committed - mass).max(0.0);
        self.captured = (self.captured - mass).max(0.0);
    }
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum Followup {
    DeclinedWebhook,
    CapturedWebhook,
    Poll,
}

#[derive(Default)]
struct WorkerCalls {
    active: BTreeMap<WorkerDelivery, ActiveCall>,
    detached: BTreeMap<WorkerDelivery, f64>,
    outcomes: BTreeMap<(usize, WorkerDelivery), WorkerReply>,
    followups: BTreeMap<(usize, WorkerDelivery, Followup), Settled>,
    webhook_refunds: BTreeMap<WorkerDelivery, WebhookRefund>,
    rate_retries: BTreeMap<(usize, usize, WorkerDelivery), RateRetry>, // due, attempt, delivery
    scheduling_delivery: Option<WorkerDelivery>,
    scheduling_cancelled: f64,
    unresolved: BTreeMap<WorkerDelivery, Settled>,
    authorizations: BTreeMap<AuthorizationKey, Authorization>,
    authorization_events: BTreeSet<(usize, bool, AuthorizationKey)>, // due, terminal, cohort
    settlements: Vec<PaymentSettlement>,
    missing_captures: f64,
    restarted_at: Option<usize>,
    blocked_captures: f64,
    restoring_captures: f64,
    provider_totals: [f64; 9],
}

impl WorkerCalls {
    fn track_restore(&mut self, delivery: WorkerDelivery, orders: Settled) {
        if orders.restored > 0.0 && self.webhook_refunds.contains_key(&delivery) {
            self.settlements.push(PaymentSettlement {
                key: PaymentSettlementKey::Restore(delivery),
                orders,
            });
        }
    }

    fn schedule_authorization(&mut self, key: AuthorizationKey, mass: f64, early: f64) {
        let payment = self.authorizations.entry(key).or_default();
        payment.mass += mass;
        payment.early += mass * early;
        payment.cancelled += mass * self.scheduling_cancelled;
        if let Some(reply) = key.reply {
            self.authorization_events.insert((reply, false, key));
        }
        self.authorization_events.insert((key.finish, true, key));
    }

    fn receive_authorizations(
        &mut self,
        k: usize,
        mass: &mut [f64; CHANNELS],
        mut expiry: Option<&mut PendingExpiry>,
    ) -> f64 {
        let mut acked = 0.0;
        while self
            .authorization_events
            .first()
            .is_some_and(|(at, _, _)| *at <= k)
        {
            let (_, terminal, key) = self
                .authorization_events
                .pop_first()
                .expect("due authorization event");
            let (_, created) = key.delivery;
            let payment = self
                .authorizations
                .get_mut(&key)
                .expect("scheduled authorization");
            let authorized_mass = payment.mass;
            if terminal {
                payment.finished = true;
                if key.captures {
                    let open = (payment.mass - payment.settling).max(0.0);
                    let (unmatched, refunded) = if let Some(pending) = expiry.as_deref_mut() {
                        pending.complete_authorized_capture(created, open, payment.settling)
                    } else {
                        self.unresolved.entry(key.delivery).or_default().confirmed +=
                            (open - payment.cancelled).max(0.0);
                        if let Some(refund) = self.webhook_refunds.get_mut(&key.delivery) {
                            refund.cancelled += payment.cancelled;
                            refund.captured += payment.cancelled;
                        }
                        (open, 0.0)
                    };
                    let in_sql = (payment.settling - payment.committed).max(0.0);
                    mass[CH_PAY_CAP] += payment.mass;
                    mass[CH_REFUNDED] += refunded;
                    mass[CH_LATE_DELTA] += unmatched + in_sql - payment.committed;
                    mass[CH_LATE_CAP] += unmatched + in_sql + refunded;
                    self.blocked_captures += in_sql;
                    self.missing_captures = (self.missing_captures - payment.committed).max(0.0);
                }
            } else if self
                .restarted_at
                .is_none_or(|restart| key.delivery.0 >= restart)
            {
                let open = (payment.mass - payment.settling - payment.cancelled).max(0.0);
                let confirmed = expiry
                    .as_deref_mut()
                    .map_or(open, |pending| pending.claim_authorized(created, open));
                payment.settling += confirmed;
                if confirmed > 0.0 {
                    self.settlements.push(
                        key.confirmation(confirmed, payment.early * (confirmed / payment.mass)),
                    );
                }
                let released = payment.mass;
                acked += (released - confirmed).max(0.0);
                self.release_call(key.delivery, released);
            }
            if (!terminal || key.reply.is_none())
                && self
                    .restarted_at
                    .is_some_and(|restart| key.delivery.0 < restart)
                && let Some(detached) = self.detached.get_mut(&key.delivery)
            {
                *detached = (*detached - authorized_mass).max(0.0);
                if *detached <= 1e-12 {
                    self.detached.remove(&key.delivery);
                }
            }
            self.retire_authorization(key);
        }
        acked
    }

    fn commit_authorization(&mut self, key: AuthorizationKey, mass: f64) -> f64 {
        let payment = self
            .authorizations
            .get_mut(&key)
            .expect("authorized confirmation");
        payment.committed += mass;
        let mismatch = if payment.finished && key.captures {
            self.blocked_captures = (self.blocked_captures - mass).max(0.0);
            -mass
        } else {
            self.missing_captures += mass;
            mass
        };
        self.retire_authorization(key);
        mismatch
    }

    fn retire_authorization(&mut self, key: AuthorizationKey) {
        if self
            .authorizations
            .get(&key)
            .is_some_and(|payment| payment.finished && payment.settling <= payment.committed)
            && key
                .reply
                .is_none_or(|reply| !self.authorization_events.contains(&(reply, false, key)))
        {
            self.authorizations.remove(&key);
        }
    }

    fn claim_authorizations(
        &mut self,
        k: usize,
        oldest: usize,
        mut expiry: Option<&mut PendingExpiry>,
    ) -> Vec<PaymentSettlement> {
        let mut confirmations = Vec::new();
        for (&key, payment) in &mut self.authorizations {
            if key.authorized > k || key.delivery.1 > oldest || payment.finished {
                continue;
            }
            let open = (payment.mass - payment.settling - payment.cancelled).max(0.0);
            let confirmed = expiry.as_deref_mut().map_or(open, |pending| {
                pending.claim_authorized(key.delivery.1, open)
            });
            if confirmed > 1e-12 {
                payment.settling += confirmed;
                confirmations.push(key.confirmation(confirmed, 0.0));
            }
        }
        confirmations
    }

    fn schedule(
        &mut self,
        started: usize,
        due: usize,
        mass: &mut [f64; CHANNELS],
        has_expiry: bool,
    ) {
        let pending_settle = std::mem::take(&mut mass[CH_PENDING_SETTLE]);
        let pending_ack = std::mem::take(&mut mass[CH_PENDING_ACK]);
        let late_authorization = std::mem::take(&mut mass[CH_LATE_AUTHORIZATION]);
        let pending_capture = mass[CH_PAY_CAP].min(pending_settle);
        let pending_failure = mass[CH_PAY_FAIL].min(pending_settle - pending_capture);
        let captured = mass[CH_PAY_CAP] - pending_capture - late_authorization;
        let failed = mass[CH_PAY_FAIL] + mass[CH_PAY_ERR] - pending_failure;
        let confirmed = std::mem::take(&mut mass[CH_CONFIRMED]);
        let early = std::mem::take(&mut mass[CH_EARLY]);
        let restored = std::mem::take(&mut mass[CH_RESTORED]);
        let timed_out = std::mem::take(&mut mass[CH_PAY_TO]);
        let late = std::mem::take(&mut mass[CH_LATE_DELTA]);
        let late_captured = std::mem::take(&mut mass[CH_LATE_CAP]);
        if captured
            + failed
            + confirmed
            + restored
            + timed_out
            + late_captured
            + late.abs()
            + pending_settle
            + pending_ack
            + late_authorization
            > 0.0
        {
            let delivery = self.scheduling_delivery.unwrap_or((started, started));
            let reply = self.outcomes.entry((due, delivery)).or_default();
            let cancelled = if has_expiry {
                0.0
            } else {
                self.scheduling_cancelled
            };
            let pending = 1.0 - cancelled;
            reply.settlement.confirmed += confirmed * pending;
            reply.replayed_confirmation += mass[CH_REPLAY].min(confirmed) * pending;
            reply.settlement.early += early * pending;
            reply.settlement.restored += restored * pending;
            reply.captured += captured * pending;
            reply.failed += failed * pending;
            reply.rate_rejected += mass[CH_RL].min(restored) * pending;
            reply.timed_out += timed_out * pending;
            reply.late += late * pending;
            reply.late_captured += late_captured * pending;
            reply.cancelled_capture += captured * cancelled;
            reply.cancelled_terminal += (confirmed + restored) * cancelled;
            reply.pending_outcome.confirmed += pending_capture * pending;
            reply.pending_outcome.restored += pending_failure * pending;
            reply.cancelled_capture += pending_capture * cancelled;
            reply.pending_ack += pending_ack;
            reply.late_authorization += late_authorization;
        }
    }

    fn release_call(&mut self, key: WorkerDelivery, released: f64) {
        if let Some(inflight) = self.active.get_mut(&key) {
            inflight.remaining -= released;
            if inflight.remaining <= 1e-12 {
                self.active.remove(&key);
            }
        }
    }

    fn receive(
        &mut self,
        k: usize,
        mass: &mut [f64; CHANNELS],
        mut pending: Option<&mut PendingExpiry>,
    ) -> (f64, f64) {
        let mut acked = 0.0;
        let mut captured_restore = 0.0;
        while self
            .outcomes
            .first_key_value()
            .is_some_and(|(&(due, _), _)| due <= k)
        {
            let ((_, key @ (started, created)), reply) =
                self.outcomes.pop_first().expect("checked due reply");
            let active = self.restarted_at.is_none_or(|restart| started >= restart);
            if active && reply.pending_ack > 0.0 {
                self.release_call(key, reply.pending_ack);
                acked += reply.pending_ack;
            }
            if reply.pending_outcome.total() > 0.0
                && let Some(inflight) = self.detached.get_mut(&key)
            {
                *inflight = (*inflight - reply.pending_outcome.total()).max(0.0);
                if *inflight <= 1e-12 {
                    self.detached.remove(&key);
                }
            }
            if let Some(pending) = pending.as_deref_mut() {
                let (capture, refund) = pending.complete_payment(
                    created,
                    Settled {
                        confirmed: reply.captured + reply.pending_outcome.confirmed,
                        restored: reply.failed + reply.pending_outcome.restored,
                        ..Settled::default()
                    },
                );
                mass[CH_LATE_DELTA] += capture;
                mass[CH_LATE_CAP] += capture + refund;
                mass[CH_REFUNDED] += refund;
                if active {
                    let late = self
                        .webhook_refunds
                        .get(&key)
                        .map_or(0.0, |window| window.late_available);
                    let (orders, captured_restore) =
                        pending.settle_followup(created, reply.settlement, late);
                    if let Some(window) = self.webhook_refunds.get_mut(&key) {
                        window.late_available =
                            (window.late_available - orders.confirmed - captured_restore).max(0.0);
                        window.cancelled += captured_restore;
                        window.captured += captured_restore;
                    }
                    self.track_restore(
                        key,
                        Settled {
                            restored: captured_restore,
                            ..Settled::default()
                        },
                    );
                    let terminal = reply.settlement.total() + reply.timed_out;
                    self.release_call(key, terminal);
                    acked += (terminal - orders.total()).max(0.0);
                    mass[CH_CONFIRMED] += orders.confirmed;
                    mass[CH_EARLY] += orders.early;
                    mass[CH_RESTORED] += orders.restored;
                    mass[CH_PAY_TO] += reply.timed_out;
                    mass[CH_LATE_DELTA] -= orders.confirmed;
                }
                if reply.late_authorization > 0.0 {
                    self.receive_late_authorization(
                        key,
                        reply.late_authorization,
                        mass,
                        Some(pending),
                    );
                }
                continue;
            }
            let mut pending_capture = 0.0;
            let mut confirmed_capture = 0.0;
            let cancelled = self.webhook_refunds.get_mut(&key).map_or(0.0, |refund| {
                let capture = (reply.captured + reply.pending_outcome.confirmed)
                    .min((refund.cancelled - refund.captured).max(0.0));
                refund.captured += capture;
                refund.cancelled
            });
            if reply.pending_outcome.total() > 0.0 {
                let confirmed = (reply.pending_outcome.confirmed - cancelled).max(0.0);
                let restored = (reply.pending_outcome.restored
                    - (cancelled - reply.pending_outcome.confirmed).max(0.0))
                .max(0.0);
                if confirmed + restored > 0.0 {
                    let outcomes = self.unresolved.entry(key).or_default();
                    outcomes.confirmed += confirmed;
                    outcomes.restored += restored;
                }
                mass[CH_LATE_DELTA] += reply.pending_outcome.confirmed;
                mass[CH_LATE_CAP] += reply.pending_outcome.confirmed;
            }
            mass[CH_LATE_DELTA] += reply.cancelled_capture;
            mass[CH_LATE_CAP] += reply.cancelled_capture;
            if active {
                let mut orders = reply.settlement;
                let mut timeout_capture = 0.0;
                acked += reply.cancelled_terminal;
                if let Some(call) = self.active.get_mut(&key) {
                    call.cancelled = (call.cancelled - reply.cancelled_terminal).max(0.0);
                    let replayed = reply.replayed_confirmation;
                    pending_capture = (reply.captured - (orders.confirmed - replayed)).max(0.0);
                    call.captured += pending_capture;
                    call.failed += reply.failed;
                    let claimed_replay = call.claimed.confirmed.min(replayed);
                    call.claimed.confirmed -= claimed_replay;
                    orders.confirmed -= claimed_replay;
                    orders.early = (orders.early - claimed_replay).max(0.0);
                    confirmed_capture = call.captured.min(replayed - claimed_replay);
                    call.captured -= confirmed_capture;
                    let claimed_timeout = call
                        .claimed
                        .confirmed
                        .min(reply.timed_out)
                        .min(orders.restored);
                    call.claimed.confirmed -= claimed_timeout;
                    orders.restored -= claimed_timeout;
                    let claimed_failure = call.claimed.restored.min(orders.restored);
                    call.claimed.restored -= claimed_failure;
                    orders.restored -= claimed_failure;
                    acked += claimed_replay + claimed_timeout + claimed_failure;
                    let restoring = call
                        .captured
                        .min(reply.timed_out - claimed_timeout)
                        .min(orders.restored);
                    call.captured -= restoring;
                    call.failed = (call.failed - (orders.restored - restoring)).max(0.0);
                    timeout_capture = restoring;
                }
                mass[CH_CONFIRMED] += orders.confirmed;
                mass[CH_EARLY] += orders.early;
                mass[CH_RESTORED] += orders.restored;
                if let Some(refund) = self.webhook_refunds.get_mut(&key) {
                    refund.cancelled += orders.restored;
                    let captured = refund.late_available.min(orders.restored);
                    refund.late_available -= captured;
                    refund.captured += captured + timeout_capture;
                    if let Some(outcome) = self.unresolved.get_mut(&key) {
                        outcome.confirmed = (outcome.confirmed - captured).max(0.0);
                    }
                } else {
                    captured_restore += timeout_capture;
                }
                self.track_restore(
                    key,
                    Settled {
                        restored: orders.restored,
                        ..Settled::default()
                    },
                );
                let mut timed_out = orders.restored.min(reply.timed_out);
                if timed_out > 0.0 && !self.authorizations.is_empty() {
                    for (_, payment) in self
                        .authorizations
                        .iter_mut()
                        .filter(|(auth, _)| auth.delivery == key && auth.reply.is_none())
                    {
                        let cancelled = timed_out
                            .min((payment.mass - payment.cancelled - payment.settling).max(0.0));
                        payment.cancelled += cancelled;
                        timed_out -= cancelled;
                        if timed_out <= 1e-12 {
                            break;
                        }
                    }
                }
                mass[CH_PAY_TO] += reply.timed_out;
                self.release_call(key, reply.settlement.total() + reply.cancelled_terminal);
            } else if let Some(inflight) = self.detached.get_mut(&key) {
                pending_capture = reply.captured.min(*inflight);
                let declined = reply.failed.min(*inflight - pending_capture);
                let outcome = self.unresolved.entry(key).or_default();
                outcome.confirmed += pending_capture;
                outcome.restored += declined;
                *inflight = (*inflight - pending_capture - declined - reply.rate_rejected).max(0.0);
                if *inflight <= 1e-12 {
                    self.detached.remove(&key);
                }
            }
            mass[CH_LATE_DELTA] += if pending_capture > 0.0 {
                reply.late.max(pending_capture)
            } else {
                reply.late
            } - confirmed_capture;
            mass[CH_LATE_CAP] += reply.late_captured.max(pending_capture);
            if reply.late_authorization > 0.0 {
                self.receive_late_authorization(key, reply.late_authorization, mass, None);
            }
            if self
                .webhook_refunds
                .get(&key)
                .is_some_and(|refund| refund.last_delivery <= k && refund.captured <= 1e-12)
                && !self
                    .followups
                    .contains_key(&(k, key, Followup::CapturedWebhook))
                && !self.followups.contains_key(&(k, key, Followup::Poll))
            {
                self.webhook_refunds.remove(&key);
            }
        }
        self.restoring_captures += captured_restore;
        (acked, captured_restore)
    }

    fn receive_late_authorization(
        &mut self,
        delivery: WorkerDelivery,
        captured: f64,
        mass: &mut [f64; CHANNELS],
        expiry: Option<&mut PendingExpiry>,
    ) {
        let window = self.webhook_refunds.entry(delivery).or_default();
        let late = if let Some(pending) = expiry {
            let (late, refunded) = pending.complete_late_authorization(delivery.1, captured);
            mass[CH_REFUNDED] += refunded;
            window.late_available += late;
            late
        } else {
            let cancelled = captured.min((window.cancelled - window.captured).max(0.0));
            window.captured += cancelled;
            let outcome = self.unresolved.entry(delivery).or_default();
            let declined = outcome.restored.min(captured);
            outcome.restored -= declined;
            outcome.confirmed += captured - cancelled;
            if let Some(call) = self.active.get_mut(&delivery) {
                call.failed = (call.failed - (captured - declined)).max(0.0);
            }
            window.late_available += captured - cancelled;
            captured
        };
        mass[CH_LATE_DELTA] += late;
        mass[CH_LATE_CAP] += captured;
    }

    fn take_followups(
        &mut self,
        k: usize,
        online: bool,
        mut expiry: Option<&mut PendingExpiry>,
    ) -> (Settled, f64) {
        let mut settled = Settled::default();
        let mut refunded = 0.0;
        let mut completed = Vec::new();
        while self
            .followups
            .first_key_value()
            .is_some_and(|(&(due, _, _), _)| due <= k)
        {
            let ((_, delivery @ (_, created), signal), mut requested) =
                self.followups.pop_first().expect("checked due follow-up");
            let window = self.webhook_refunds.get_mut(&delivery);
            if window
                .as_ref()
                .is_some_and(|window| k >= window.last_delivery)
            {
                completed.push(delivery);
            }
            if !online {
                continue;
            }
            let late = window.as_ref().map_or(0.0, |window| window.late_available);
            let mut late_decline = 0.0;
            match signal {
                Followup::CapturedWebhook => {
                    if let Some(window) = self.webhook_refunds.get_mut(&delivery) {
                        let refund = window.cancelled.min(requested.confirmed);
                        window.refund(refund);
                        refunded += refund;
                        requested.confirmed -= refund;
                    }
                }
                Followup::DeclinedWebhook => late_decline = late,
                Followup::Poll => {
                    let captured = requested.restored.min(late);
                    requested.confirmed += captured;
                    requested.restored -= captured;
                }
            }
            let (orders, captured_restore) = if let Some(pending) = expiry.as_deref_mut() {
                pending.settle_followup(created, requested, late_decline)
            } else if let Some(outcomes) = self.unresolved.get_mut(&delivery) {
                let confirmed = requested.confirmed.min(outcomes.confirmed);
                let restored = requested.restored.min(outcomes.restored);
                let captured_restore = (requested.restored - restored)
                    .min(late_decline)
                    .min((outcomes.confirmed - confirmed).max(0.0));
                outcomes.confirmed -= confirmed + captured_restore;
                outcomes.restored -= restored;
                if outcomes.total() <= 1e-12 {
                    self.unresolved.remove(&delivery);
                }
                (
                    Settled {
                        confirmed,
                        restored: restored + captured_restore,
                        ..Settled::default()
                    },
                    captured_restore,
                )
            } else if let Some(call) = self.active.get_mut(&delivery) {
                let confirmed = requested.confirmed.min(call.captured);
                let restored = requested.restored.min(call.failed);
                call.captured -= confirmed;
                call.failed -= restored;
                call.claimed.confirmed += confirmed;
                call.claimed.restored += restored;
                (
                    Settled {
                        confirmed,
                        restored,
                        ..Settled::default()
                    },
                    0.0,
                )
            } else {
                continue;
            };
            if let Some(window) = self.webhook_refunds.get_mut(&delivery) {
                window.late_available =
                    (window.late_available - orders.confirmed - captured_restore).max(0.0);
                window.cancelled += if expiry.is_some() {
                    captured_restore
                } else {
                    orders.restored
                };
                window.captured += captured_restore;
            }
            let tracked = if expiry.is_some() {
                captured_restore
            } else {
                orders.restored
            };
            self.track_restore(
                delivery,
                Settled {
                    restored: tracked,
                    system_restored: tracked,
                    ..Settled::default()
                },
            );
            settled.confirmed += orders.confirmed;
            settled.restored += orders.restored;
        }
        for delivery in completed {
            if self
                .webhook_refunds
                .get(&delivery)
                .is_some_and(|refund| refund.captured <= 1e-12)
            {
                self.webhook_refunds.remove(&delivery);
            }
        }
        (settled, refunded)
    }

    fn claim(
        &mut self,
        k: usize,
        oldest: Option<usize>,
        selected: &mut BTreeMap<usize, Settled>,
    ) -> f64 {
        let mut protected = self.blocked_captures
            + self.restoring_captures
            + self.missing_captures
            + self
                .unresolved
                .values()
                .map(|orders| orders.confirmed)
                .sum::<f64>();
        self.webhook_refunds.retain(|_, refund| {
            refund.refund(refund.captured.min(refund.committed));
            // Keep outstanding captures after the last webhook so a later scan sees their status.
            protected += refund.captured;
            refund.captured > 1e-12 || refund.last_delivery > k
        });
        self.unresolved.retain(|&delivery @ (_, created), orders| {
            if oldest.is_some_and(|oldest| created <= oldest) {
                let restored = if let Some(window) = self.webhook_refunds.get_mut(&delivery) {
                    window.cancelled += orders.restored;
                    window.late_available = (window.late_available - orders.confirmed).max(0.0);
                    if orders.restored > 0.0 {
                        self.settlements.push(PaymentSettlement {
                            key: PaymentSettlementKey::Restore(delivery),
                            orders: Settled {
                                restored: orders.restored,
                                ..Settled::default()
                            },
                        });
                    }
                    0.0
                } else {
                    orders.restored
                };
                let cohort = selected.entry(created).or_default();
                cohort.confirmed += orders.confirmed;
                cohort.restored += restored;
                false
            } else {
                true
            }
        });
        for (&delivery @ (_, created), call) in &mut self.active {
            protected += call.captured;
            if call.captured + call.failed > 0.0 && oldest.is_some_and(|oldest| created <= oldest) {
                let captured = std::mem::take(&mut call.captured);
                let failed = std::mem::take(&mut call.failed);
                let restored = if let Some(window) = self.webhook_refunds.get_mut(&delivery) {
                    window.cancelled += failed;
                    if failed > 0.0 {
                        self.settlements.push(PaymentSettlement {
                            key: PaymentSettlementKey::Restore(delivery),
                            orders: Settled {
                                restored: failed,
                                ..Settled::default()
                            },
                        });
                    }
                    0.0
                } else {
                    failed
                };
                call.claimed.confirmed += captured;
                call.claimed.restored += failed;
                let orders = selected.entry(created).or_default();
                orders.confirmed += captured;
                orders.restored += restored;
            }
        }
        protected
    }

    fn claim_rate_retries(
        &mut self,
        oldest: Option<usize>,
        selected: &mut BTreeMap<usize, Settled>,
        mut expiry: Option<&mut PendingExpiry>,
    ) {
        let Some(oldest) = oldest else { return };
        for (&(_, _, delivery @ (_, created)), retry) in &mut self.rate_retries {
            let waiting = retry.mass - retry.cancelled;
            if created > oldest || waiting <= 1e-12 {
                continue;
            }
            retry.cancelled = retry.mass;
            let restored = if let Some(pending) = expiry.as_deref_mut() {
                pending.claim_rate_retry(created, waiting)
            } else {
                if let Some(call) = self.active.get_mut(&delivery) {
                    call.cancelled += waiting;
                } else if let Some(detached) = self.detached.get_mut(&delivery) {
                    *detached = (*detached - waiting).max(0.0);
                    if *detached <= 1e-12 {
                        self.detached.remove(&delivery);
                    }
                }
                waiting
            };
            if restored > 0.0 {
                selected.entry(created).or_default().restored += restored;
            }
        }
    }
}

pub(crate) struct PaymentStage {
    pub fail: f64,
    pub err: f64,
    pub unknown: f64,
    pub pending_p: f64,
    pub deadline_s: f64,
    pub has_expiry: bool,
    /// The latency probes `L_j` (s).
    pub lat: [f64; PROBES],
    dt_s: f64,
    horizon: usize,
    legacy: bool,
    max_attempts: usize,
    retry_bo: Vec<[f64; PROBES]>,
    retry_bo_means: Vec<f64>,
    delayed_cap: Option<(f64, f64)>,
    pending_cfg: Option<PendingCfg>,
    webhooks: Option<WebhookCfg>,
    rate_limit: Option<RateLimitState>,
    /// Delayed 429 retry lines per attempt index `1..max_attempts`, `[mass, early_mass]`.
    rl_retry: Vec<DelayLine<2>>,
    /// Running EWMA extra hold added per call from 429 retries.
    rl_hold_add_s: f64,
    line: DelayLine<CHANNELS>,
    exp: Option<ExpiryCfg>,
    expiry_sql: Option<ExpirySql>,
    pending_expiry: Option<PendingExpiry>,
    worker_calls: Option<WorkerCalls>,
    expirable_pending: f64,
    cancelled_awaiting_cap: f64,
    pending_captured: f64,
    pub(crate) chaos_delay_s: f64,
    fault_delay_s: f64,
    provider_down: bool,
    interruption_s: f64,
    pub(crate) chaos_fail_prob: f64,
    max_s: f64,
}

fn ticks(d_s: f64, dt_s: f64) -> usize {
    ((d_s / dt_s).ceil() as usize).max(1)
}

fn add_unit(v: &mut [f64; CHANNELS], ch: usize, amt: f64) {
    v[ch] += amt;
}

impl PaymentStage {
    /// Mass due at or after `horizon_ticks` (the run's tick count) is dropped.
    pub(crate) fn new(
        cfg: &PaymentConfig,
        payment_window_ms: u32,
        payment_retry: &RetryPolicy,
        expiry: Option<&ReservationExpiryConfig>,
        dt_s: f64,
        horizon_ticks: usize,
    ) -> PaymentStage {
        let deadline_s = f64::from(cfg.timeout_ms.min(payment_window_ms)) / 1e3;
        let window_s = f64::from(payment_window_ms) / 1e3;
        let lat: [f64; PROBES] = std::array::from_fn(|j| quantile_s(&cfg.latency, probe_u(PAY, j)));

        let max_attempts = (payment_retry.max_attempts as usize).max(1);
        let retry_bo: Vec<[f64; PROBES]> = (1..max_attempts)
            .map(|r| {
                let mut bo = client::backoff_s(&payment_retry.backoff, r);
                for x in &mut bo {
                    *x = (*x).max(0.001);
                }
                bo
            })
            .collect();
        let retry_bo_means: Vec<f64> = retry_bo
            .iter()
            .map(|bo| bo.iter().sum::<f64>() / PROBES as f64)
            .collect();

        let delayed_cap = match cfg.capture {
            Capture::Immediate {} => None,
            Capture::Delayed {
                after_ms,
                auto_void_ms,
            } => Some((f64::from(after_ms) / 1e3, f64::from(auto_void_ms) / 1e3)),
        };

        let pending_cfg = match &cfg.pending {
            PendingMode::Off {} => None,
            PendingMode::On {
                prob,
                settle,
                settle_fail_prob,
                status_check,
            } => Some(PendingCfg {
                prob: *prob,
                settle: std::array::from_fn(|j| quantile_s(settle, probe_u(PAY, j))),
                settle_fail: *settle_fail_prob,
                first_after_s: f64::from(status_check.first_after_ms) / 1e3,
                interval_s: f64::from(status_check.interval_ms) / 1e3,
                max_checks: status_check.max_checks,
            }),
        };

        let webhooks = match &cfg.webhooks {
            Webhooks::Off {} => None,
            Webhooks::On {
                delay,
                duplicate_prob,
                late_auth_prob,
                late_auth_delay,
            } => Some(WebhookCfg {
                delay: std::array::from_fn(|j| quantile_s(delay, probe_u(PAY, j))),
                dup: *duplicate_prob,
                late_auth_prob: *late_auth_prob,
                late_auth_delay: std::array::from_fn(|j| {
                    quantile_s(late_auth_delay, probe_u(PAY, j))
                }),
            }),
        };

        let rate_limit = if cfg.rate_limit_per_s > 0 {
            let r = f64::from(cfg.rate_limit_per_s);
            Some(RateLimitState {
                rate_per_s: r,
                cap: r,
                tokens: r,
                refill: 0.0,
            })
        } else {
            None
        };

        let mut max_s = lat.iter().fold(deadline_s.max(window_s), |a, &l| a.max(l));
        let max_bo_sum: f64 = retry_bo
            .iter()
            .map(|b| b.iter().fold(0.0_f64, |a, &v| a.max(v)))
            .sum();
        max_s = max_s.max(lat.iter().fold(0.0_f64, |a, &l| a.max(l)) + max_bo_sum);
        max_s = max_s.max(deadline_s + max_bo_sum);
        if let Some((after_s, _)) = delayed_cap {
            max_s = max_s.max(deadline_s + max_bo_sum + after_s);
        }
        let max_wh = webhooks
            .as_ref()
            .map_or(0.0, |w| w.delay.iter().fold(0.0_f64, |a, &d| a.max(d)));
        let max_la = webhooks.as_ref().map_or(0.0, |w| {
            w.late_auth_delay.iter().fold(0.0_f64, |a, &d| a.max(d))
        });
        if max_la > 0.0 {
            max_s = max_s.max(lat.iter().fold(0.0_f64, |a, &l| a.max(l)) + max_la + max_wh);
        }
        if let Some(pc) = &pending_cfg {
            let max_set = pc.settle.iter().fold(0.0_f64, |a, &s| a.max(s));
            let poll_span = if pc.max_checks > 0 {
                pc.first_after_s + f64::from(pc.max_checks - 1) * pc.interval_s
            } else {
                0.0
            };
            max_s = max_s
                .max(lat.iter().fold(0.0_f64, |a, &l| a.max(l)) + max_set.max(poll_span) + max_wh);
        }

        let reach = ticks(max_s, dt_s).min(horizon_ticks.max(2));
        let rl_retry = retry_bo
            .iter()
            .map(|bo| {
                let r_ticks = ticks(bo.iter().fold(0.0_f64, |a, &x| a.max(x)), dt_s)
                    .min(horizon_ticks.max(2));
                DelayLine::new(r_ticks)
            })
            .collect();

        let exp = expiry.map(|e| ExpiryCfg {
            interval_ticks: ticks(f64::from(e.interval_ms) / 1e3, dt_s),
            batch: f64::from(e.batch),
            window_s,
        });

        PaymentStage {
            fail: cfg.fail_prob,
            err: cfg.error_prob,
            unknown: cfg.unknown_outcome_prob,
            pending_p: pending_cfg.as_ref().map_or(0.0, |p| p.prob),
            deadline_s,
            has_expiry: exp.is_some(),
            lat,
            dt_s,
            horizon: horizon_ticks,
            legacy: crate::payment::p2a_path(cfg, payment_retry),
            max_attempts,
            retry_bo,
            retry_bo_means,
            delayed_cap,
            pending_cfg,
            webhooks,
            rate_limit,
            rl_retry,
            rl_hold_add_s: 0.0,
            line: DelayLine::new(reach),
            exp,
            expiry_sql: None,
            pending_expiry: None,
            worker_calls: None,
            expirable_pending: 0.0,
            cancelled_awaiting_cap: 0.0,
            pending_captured: 0.0,
            chaos_delay_s: 0.0,
            fault_delay_s: 0.0,
            provider_down: false,
            interruption_s: f64::INFINITY,
            chaos_fail_prob: 0.0,
            max_s,
        }
    }

    pub(crate) fn with_max_chaos(mut self, max_chaos_s: f64) -> Self {
        if max_chaos_s > 0.0 {
            let reach = ticks(self.max_s + max_chaos_s, self.dt_s).min(self.horizon.max(2));
            self.line = DelayLine::new(reach);
        }
        self
    }

    pub(super) fn for_worker(mut self) -> Self {
        // Exact's worker always uses the status-aware provider, even with default settings.
        self.legacy = false;
        self
    }

    pub(super) fn track_worker_restarts(mut self, enabled: bool) -> Self {
        self.worker_calls = enabled.then(WorkerCalls::default);
        self
    }

    pub(super) fn tracks_worker_restarts(&self) -> bool {
        self.worker_calls.is_some()
    }

    pub(super) fn worker_in_flight(&self) -> f64 {
        self.worker_calls.as_ref().map_or(0.0, |calls| {
            calls.active.values().map(|call| call.remaining).sum()
        })
    }

    pub(super) fn finish_worker_restores(&mut self, captured: f64) {
        if let Some(calls) = &mut self.worker_calls {
            calls.restoring_captures = (calls.restoring_captures - captured).max(0.0);
        }
    }

    pub(super) fn interrupt_worker(&mut self, k: usize, aborted: Settled) -> f64 {
        let Some(calls) = &mut self.worker_calls else {
            return 0.0;
        };
        let interrupted = calls.active.values().map(|call| call.remaining).sum();
        calls.restarted_at = Some(k);
        if self.pending_expiry.is_some() {
            calls.active.clear();
        } else {
            for (key, call) in std::mem::take(&mut calls.active) {
                let remaining = (call.remaining
                    - call.captured
                    - call.failed
                    - call.claimed.total()
                    - call.cancelled)
                    .max(0.0);
                if remaining > 1e-12 {
                    calls.detached.insert(key, remaining);
                }
                if call.captured + call.failed > 0.0 {
                    let orders = calls.unresolved.entry(key).or_default();
                    orders.confirmed += call.captured;
                    orders.restored += call.failed;
                }
            }
        }
        calls.restoring_captures = (calls.restoring_captures - aborted.captured_restore).max(0.0);
        calls.blocked_captures += aborted.confirmed - aborted.authorized + aborted.captured_restore;
        interrupted
    }

    pub(super) fn take_payment_settlements(&mut self) -> Vec<PaymentSettlement> {
        self.worker_calls
            .as_mut()
            .map_or_else(Vec::new, |calls| std::mem::take(&mut calls.settlements))
    }

    pub(super) fn commit_payment_settlement(&mut self, settlement: PaymentSettlement) -> f64 {
        let calls = self
            .worker_calls
            .as_mut()
            .expect("tracked payment settlement");
        match settlement.key {
            PaymentSettlementKey::Authorization(key) => {
                calls.commit_authorization(key, settlement.orders.confirmed)
            }
            PaymentSettlementKey::Restore(delivery) => {
                if let Some(refund) = calls.webhook_refunds.get_mut(&delivery) {
                    refund.committed =
                        (refund.committed + settlement.orders.restored).min(refund.cancelled);
                }
                0.0
            }
        }
    }

    pub(super) fn claim_authorizations(&mut self, k: usize, age: usize) -> Vec<PaymentSettlement> {
        match (k.checked_sub(age), self.worker_calls.as_mut()) {
            (Some(oldest), Some(calls)) => {
                calls.claim_authorizations(k, oldest, self.pending_expiry.as_mut())
            }
            _ => Vec::new(),
        }
    }

    pub(super) fn with_expiry_sql(mut self, topo: &Topology) -> Self {
        self.expiry_sql = ExpirySql::new(topo, self.dt_s);
        if self.exp.is_some()
            && (self.worker_calls.is_some() || super::queue::reconciles_expiry(topo))
        {
            self.pending_expiry = Some(PendingExpiry::default());
        }
        self
    }

    pub(super) fn reserve_relay_order(&mut self, created: usize, mass: f64) {
        if let (Some(exp), Some(pending), Some(_)) =
            (self.exp, &mut self.pending_expiry, &self.worker_calls)
        {
            pending.reserve_unpaid(
                created,
                created.saturating_add(ticks(exp.window_s, self.dt_s)),
                mass,
            );
        }
    }

    pub(super) fn take_expired_unpaid(&mut self) -> BTreeMap<usize, f64> {
        self.pending_expiry
            .as_mut()
            .map_or_else(BTreeMap::new, PendingExpiry::take_expired_unpaid)
    }

    pub(super) fn claim_unpaid(&mut self, created: usize, mass: f64) -> f64 {
        if let (Some(pending), Some(_)) = (&mut self.pending_expiry, &self.worker_calls) {
            pending.claim_unpaid(created, mass)
        } else {
            mass
        }
    }

    pub(super) fn claim_pending(
        &mut self,
        k: usize,
        age: usize,
        selected: &mut BTreeMap<usize, Settled>,
    ) -> f64 {
        let oldest = k.checked_sub(age);
        let pending = self
            .pending_expiry
            .as_mut()
            .map_or(0.0, |pending| pending.claim(oldest, selected));
        pending
            + self.worker_calls.as_mut().map_or(0.0, |calls| {
                calls.claim_rate_retries(oldest, selected, self.pending_expiry.as_mut());
                calls.claim(k, oldest, selected)
            })
    }

    pub(super) fn apply_expiry_fault(&mut self, faults: &Timeline) {
        if let Some(sql) = &mut self.expiry_sql {
            sql.apply_fault(faults);
        }
    }

    pub(super) fn apply_fault(&mut self, faults: &super::faults::Timeline, box_ix: usize) {
        let effect = faults.effect(box_ix);
        self.fault_delay_s = effect.delay_ns as f64 / 1e9;
        self.provider_down = effect.down;
        self.interruption_s = faults.time_to_interruption_s(box_ix);
    }

    /// `mass` orders (early share `early`) call the provider in tick `k`.
    pub(crate) fn start(&mut self, k: usize, mass: f64, early: f64) {
        self.start_delivery(k, None, mass, early);
    }

    pub(super) fn start_delivery(
        &mut self,
        k: usize,
        created: Option<usize>,
        mass: f64,
        early: f64,
    ) {
        if mass <= 0.0 {
            return;
        }
        if let Some(calls) = &mut self.worker_calls {
            let order_tick = created.unwrap_or(k);
            if let (Some(exp), Some(pending)) = (self.exp, &mut self.pending_expiry) {
                if created.is_some() {
                    pending.begin_payment(order_tick, mass);
                } else {
                    pending.reserve(
                        order_tick,
                        order_tick.saturating_add(ticks(exp.window_s, self.dt_s)),
                        mass,
                    );
                }
            }
            calls.active.entry((k, order_tick)).or_default().remaining += mass;
            calls.scheduling_delivery = Some((k, order_tick));
        }
        self.admit_attempt(k, 0, mass, early);
        if let Some(calls) = &mut self.worker_calls {
            calls.scheduling_delivery = None;
        }
    }

    fn admit_attempt(&mut self, k: usize, attempt: usize, mass: f64, early: f64) {
        if mass <= 0.0 {
            return;
        }
        if self.legacy && self.provider_down {
            let mut failed = [0.0; CHANNELS];
            failed[CH_PAY_FAIL] = mass;
            failed[CH_RESTORED] = mass;
            self.add(k, 0.0, failed);
            return;
        }
        let (admitted, limited) = if let Some(rl) = &mut self.rate_limit {
            let adm = mass.min(rl.tokens);
            rl.tokens -= adm;
            (adm, mass - adm)
        } else {
            (mass, 0.0)
        };
        if attempt == 0 && self.rate_limit.is_some() {
            let lim_frac = limited / mass;
            let bo0 = self.retry_bo_means.first().copied().unwrap_or(0.0);
            self.rl_hold_add_s = 0.5 * self.rl_hold_add_s + 0.5 * (lim_frac * bo0);
        }
        if limited > 0.0 {
            let mut rejected = [0.0; CHANNELS];
            rejected[CH_RL] = limited;
            if attempt + 1 >= self.max_attempts {
                rejected[CH_RESTORED] = limited;
            }
            self.add(k, 0.0, rejected);
            if attempt + 1 < self.max_attempts {
                let bo = &self.retry_bo[attempt];
                let w = limited / PROBES as f64;
                for &b in bo {
                    let at = k.saturating_add(ticks(b, self.dt_s));
                    if let Some(calls) = &mut self.worker_calls {
                        let delivery = calls.scheduling_delivery.expect("worker attempt delivery");
                        let retry = calls
                            .rate_retries
                            .entry((at, attempt + 1, delivery))
                            .or_default();
                        retry.mass += w;
                        retry.early += w * early;
                        retry.cancelled += w * calls.scheduling_cancelled;
                        if let Some(pending) = &mut self.pending_expiry {
                            pending.expect_rate_retry(delivery.1, w);
                        }
                    } else if at < self.horizon {
                        self.rl_retry[attempt].add(k, at, [w, w * early]);
                    }
                }
            }
        }
        if admitted > 0.0 {
            self.dispatch_admitted(k, attempt, admitted, early);
        }
    }

    fn dispatch_admitted(&mut self, k: usize, attempt: usize, mass: f64, early: f64) {
        let w = mass / PROBES as f64;
        let fail_eff = (self.fail + self.chaos_fail_prob).min(1.0);
        let p_err = self.err;
        let p_decl = (1.0 - p_err) * fail_eff;
        let p_pend = (1.0 - p_err) * (1.0 - fail_eff) * self.pending_p;
        let p_ok = (1.0 - p_err) * (1.0 - fail_eff) * (1.0 - self.pending_p);
        let retry_bo_sum: f64 = self.retry_bo_means.iter().sum();

        if !self.legacy && self.provider_down {
            let mut failed = [0.0; CHANNELS];
            failed[CH_PAY_FAIL] = mass;
            self.add(k, 0.0, failed);
        }

        for j in 0..PROBES {
            let l = self.lat[j] + self.chaos_delay_s + self.fault_delay_s;
            let j_wh = (j * 11 + 5) % PROBES;
            let j_la = (j * 13 + 7) % PROBES;
            let j_bo = (j * 7 + 3) % PROBES;
            let wh_d = self.webhooks.as_ref().map_or(0.0, |wh| wh.delay[j_wh]);
            let wh_m = self.webhooks.as_ref().map_or(0.0, |wh| 1.0 + wh.dup);

            let m_err = w * p_err;
            let m_decl = w * p_decl;
            let m_pend = w * p_pend;
            let m_ok = w * p_ok;

            if let Some((finish_s, timed_out)) = self.status_aware_outage(attempt, j_bo, l) {
                let mut ended = [0.0; CHANNELS];
                if timed_out {
                    ended[CH_PAY_TO] = w;
                }
                if self.retry_bo.get(attempt).is_some() {
                    ended[CH_RETRY] = w;
                }
                if let Some(exp) = self.exp.filter(|_| timed_out) {
                    let mut pending = [0.0; CHANNELS];
                    pending[CH_EXP_ENTER] = w;
                    self.add(k, exp.window_s, pending);
                } else {
                    ended[CH_RESTORED] = w;
                }
                self.add(k, finish_s, ended);
            } else if self.reply_interrupted(l) {
                let mut lost = [0.0; CHANNELS];
                lost[CH_PAY_TO] = w;
                // Exact still completes provider declines when the caller loses the reply.
                lost[CH_PAY_FAIL] = m_decl;
                if let Some(exp) = self.exp {
                    let mut pending = [0.0; CHANNELS];
                    pending[CH_EXP_ENTER] = w;
                    self.add(k, exp.window_s.max(l), pending);
                } else {
                    lost[CH_RESTORED] = w;
                }
                self.add(k, l, lost);
            } else if l <= self.deadline_s {
                // 1. Stored 500 -> provider stores Failed, replays max_attempts - 1 times, restores
                if m_err > 0.0 {
                    let mut c = [0.0; CHANNELS];
                    add_unit(&mut c, CH_PAY_ERR, m_err);
                    if self.max_attempts == 1 {
                        add_unit(&mut c, CH_RESTORED, m_err);
                    }
                    self.add(k, l, c);
                    if self.max_attempts >= 2 {
                        let mut cum = 0.0;
                        let n_bo = self.retry_bo.len();
                        for idx in 0..n_bo {
                            cum += self.retry_bo[idx][j_bo];
                            let mut rc = [0.0; CHANNELS];
                            add_unit(&mut rc, CH_REPLAY, m_err);
                            if idx + 1 == n_bo {
                                add_unit(&mut rc, CH_RESTORED, m_err);
                            }
                            self.add(k, l + cum, rc);
                        }
                    }
                }

                // 2. 402 Declined (+ optional webhooks & late authorization refund)
                if m_decl > 0.0 {
                    self.emit_declined(k, l, l, m_decl, j_wh, j_la);
                }

                // 3. 202 Pending -> async settle via webhook or status checks (or expiry)
                if m_pend > 0.0 {
                    self.emit_pending(k, l, Some(l), m_pend, j, j_wh);
                }

                // 4. 200 Captured / Authorized (known vs unknown_outcome_prob)
                if m_ok > 0.0 {
                    let m_known = m_ok * (1.0 - self.unknown);
                    let m_unk = m_ok * self.unknown;
                    if m_known > 0.0 {
                        self.emit_ok_known(k, l, m_known, early, j_wh);
                    }
                    if m_unk > 0.0 {
                        let mut c_u = [0.0; CHANNELS];
                        add_unit(&mut c_u, CH_UNKNOWN, m_unk);
                        self.add(k, l, c_u);
                        if self.max_attempts >= 2 {
                            let bo1 = self.retry_bo[0][j_bo];
                            let t_retry = (self.deadline_s + bo1).max(l + 0.001);
                            self.emit_provider_ok_only(
                                k,
                                l,
                                m_unk,
                                j_wh,
                                Some((t_retry - l, early)),
                            );
                            let mut cf = [0.0; CHANNELS];
                            add_unit(&mut cf, CH_REPLAY, m_unk);
                            self.add_inline_confirmation(&mut cf, m_unk, early);
                            self.add(k, t_retry, cf);
                        } else if let Some(exp) = self.exp {
                            let mut c_to = [0.0; CHANNELS];
                            add_unit(&mut c_to, CH_PAY_TO, m_unk);
                            self.add(k, self.deadline_s, c_to);
                            let mut c_ex = [0.0; CHANNELS];
                            add_unit(&mut c_ex, CH_EXP_ENTER, m_unk);
                            self.add(k, exp.window_s, c_ex);
                            if self.delayed_cap.is_none() {
                                let mut pc = [0.0; CHANNELS];
                                add_unit(&mut pc, CH_PAY_CAP, m_unk);
                                add_unit(&mut pc, CH_LATE_CAP, m_unk);
                                if l <= exp.window_s {
                                    add_unit(&mut pc, CH_PRE_WIN, m_unk);
                                } else {
                                    add_unit(&mut pc, CH_POST_WIN, m_unk);
                                }
                                self.add(k, l, pc);
                            } else if self.worker_calls.is_some() {
                                self.emit_provider_ok_only(k, l, m_unk, j_wh, None);
                            }
                        } else {
                            let mut c_to = [0.0; CHANNELS];
                            add_unit(&mut c_to, CH_PAY_TO, m_unk);
                            add_unit(&mut c_to, CH_RESTORED, m_unk);
                            self.add(k, self.deadline_s, c_to);
                            // Provider already completed Captured (or Authorized which auto-voids cleanly)
                            self.emit_provider_ok_only(k, l, m_unk, j_wh, None);
                            if self.delayed_cap.is_none() {
                                let mut lc = [0.0; CHANNELS];
                                add_unit(&mut lc, CH_LATE_CAP, m_unk);
                                add_unit(&mut lc, CH_LATE_DELTA, m_unk);
                                self.add(k, l, lc);
                            }
                        }
                    }
                }
            } else if self.max_attempts >= 2 {
                // Latency > deadline with retries: provider completes at `l`, caller retries at `deadline + bo1`.
                let bo1 = self.retry_bo[0][j_bo];
                let t_retry = self.deadline_s + bo1;
                if t_retry >= l {
                    // Provider finished before retry arrives: retry hits replay cleanly!
                    if m_err > 0.0 {
                        let mut c = [0.0; CHANNELS];
                        add_unit(&mut c, CH_PAY_ERR, m_err);
                        self.add(k, l, c);
                        let rem = self.max_attempts - 1;
                        let mut cum = 0.0;
                        let n_bo = self.retry_bo.len();
                        for idx in 0..n_bo {
                            if idx > 0 {
                                cum += self.retry_bo[idx][j_bo];
                            }
                            let mut rc = [0.0; CHANNELS];
                            add_unit(&mut rc, CH_REPLAY, m_err);
                            if idx + 1 == rem {
                                add_unit(&mut rc, CH_RESTORED, m_err);
                            }
                            self.add(k, t_retry + cum, rc);
                        }
                    }
                    if m_decl > 0.0 {
                        self.emit_declined(k, l, t_retry, m_decl, j_wh, j_la);
                        let mut r = [0.0; CHANNELS];
                        add_unit(&mut r, CH_REPLAY, m_decl);
                        self.add(k, t_retry, r);
                    }
                    if m_pend > 0.0 {
                        let worker_reply = self.worker_calls.is_some().then_some(t_retry);
                        self.emit_pending(k, l, worker_reply, m_pend, j, j_wh);
                        let mut r = [0.0; CHANNELS];
                        add_unit(&mut r, CH_REPLAY, m_pend);
                        self.add(k, t_retry, r);
                    }
                    if m_ok > 0.0 {
                        let m_unk = m_ok * self.unknown;
                        if m_unk > 0.0 {
                            let mut cu = [0.0; CHANNELS];
                            add_unit(&mut cu, CH_UNKNOWN, m_unk);
                            self.add(k, l, cu);
                        }
                        self.emit_provider_ok_only(k, l, m_ok, j_wh, Some((t_retry - l, early)));
                        let mut cf = [0.0; CHANNELS];
                        add_unit(&mut cf, CH_REPLAY, m_ok);
                        self.add_inline_confirmation(&mut cf, m_ok, early);
                        self.add(k, t_retry, cf);
                    }
                } else {
                    // Still in flight -> 409 Conflict -> caller gives up at t_retry
                    let mut c_to = [0.0; CHANNELS];
                    add_unit(&mut c_to, CH_PAY_TO, w);
                    if !self.has_expiry || self.worker_calls.is_none() {
                        add_unit(&mut c_to, CH_RESTORED, w);
                    }
                    self.add(k, t_retry, c_to);
                    if m_err > 0.0 {
                        let mut c = [0.0; CHANNELS];
                        add_unit(&mut c, CH_PAY_ERR, m_err);
                        self.add(k, l, c);
                    }
                    if m_decl > 0.0 {
                        self.emit_declined_unheard(k, l, m_decl, j_wh, j_la);
                    }
                    if m_pend > 0.0 {
                        self.emit_pending_on_cancelled(k, l, m_pend, j, j_wh);
                    }
                    if m_ok > 0.0 {
                        let m_unk = m_ok * self.unknown;
                        if m_unk > 0.0 {
                            let mut cu = [0.0; CHANNELS];
                            add_unit(&mut cu, CH_UNKNOWN, m_unk);
                            self.add(k, l, cu);
                        }
                        self.emit_provider_ok_only(k, l, m_ok, j_wh, None);
                        if self.delayed_cap.is_none() {
                            let mut lc = [0.0; CHANNELS];
                            add_unit(&mut lc, CH_LATE_CAP, m_ok);
                            add_unit(&mut lc, CH_LATE_DELTA, m_ok);
                            self.add(k, l, lc);
                        }
                    }
                }
            } else if let Some(exp) = self.exp {
                // Latency > deadline, no retry, ReservationExpiry active
                let mut c_to = [0.0; CHANNELS];
                add_unit(&mut c_to, CH_PAY_TO, w);
                self.add(k, self.deadline_s, c_to);
                let mut c_ex = [0.0; CHANNELS];
                add_unit(&mut c_ex, CH_EXP_ENTER, w);
                self.add(k, exp.window_s, c_ex);
                if !self.legacy
                    && m_decl + m_err > 0.0
                    && self.worker_calls.is_none()
                    && let Some(pending) = &mut self.pending_expiry
                {
                    pending.schedule_failure(
                        k,
                        k.saturating_add(ticks(l, self.dt_s)),
                        m_decl + m_err,
                    );
                }
                if m_err > 0.0 {
                    let mut c = [0.0; CHANNELS];
                    add_unit(&mut c, CH_PAY_ERR, m_err);
                    self.add(k, l, c);
                }
                if m_decl > 0.0 {
                    if self.worker_calls.is_some() {
                        self.emit_declined_unheard(k, l, m_decl, j_wh, j_la);
                    } else {
                        let mut cd = [0.0; CHANNELS];
                        add_unit(&mut cd, CH_PAY_FAIL, m_decl);
                        if wh_m > 0.0 {
                            self.add_webhook(k, l + wh_d, m_decl * wh_m);
                        }
                        self.add(k, l, cd);
                    }
                }
                if m_pend > 0.0 {
                    if self.worker_calls.is_some() {
                        self.emit_pending(k, l, None, m_pend, j, j_wh);
                    } else {
                        let mut cp = [0.0; CHANNELS];
                        add_unit(&mut cp, CH_PENDING, m_pend);
                        self.add(k, l, cp);
                    }
                }
                if m_ok > 0.0 && self.delayed_cap.is_none() {
                    let m_unk = m_ok * self.unknown;
                    if m_unk > 0.0 {
                        let mut cu = [0.0; CHANNELS];
                        add_unit(&mut cu, CH_UNKNOWN, m_unk);
                        self.add(k, l, cu);
                    }
                    let mut cp = [0.0; CHANNELS];
                    add_unit(&mut cp, CH_PAY_CAP, m_ok);
                    if l <= exp.window_s {
                        add_unit(&mut cp, CH_PRE_WIN, m_ok);
                    } else {
                        add_unit(&mut cp, CH_POST_WIN, m_ok);
                    }
                    if wh_m > 0.0 {
                        self.add_webhook(k, l + wh_d, m_ok * wh_m);
                        self.add_worker_followup(k, l + wh_d, m_ok, 0.0, true);
                    }
                    self.add(k, l, cp);
                } else if m_ok > 0.0 && self.worker_calls.is_some() {
                    self.emit_provider_ok_only(k, l, m_ok, j_wh, None);
                }
            } else {
                // P2a latency > deadline, no retry, no expiry
                let mut c_to = [0.0; CHANNELS];
                add_unit(&mut c_to, CH_PAY_TO, w);
                add_unit(&mut c_to, CH_RESTORED, w);
                self.add(k, self.deadline_s, c_to);
                if m_err > 0.0 {
                    let mut c = [0.0; CHANNELS];
                    add_unit(&mut c, CH_PAY_ERR, m_err);
                    self.add(k, l, c);
                }
                if m_decl > 0.0 {
                    self.emit_declined_unheard(k, l, m_decl, j_wh, j_la);
                }
                if m_pend > 0.0 {
                    self.emit_pending_on_cancelled(k, l, m_pend, j, j_wh);
                }
                if m_ok > 0.0 {
                    let m_unk = m_ok * self.unknown;
                    if m_unk > 0.0 {
                        let mut cu = [0.0; CHANNELS];
                        add_unit(&mut cu, CH_UNKNOWN, m_unk);
                        self.add(k, l, cu);
                    }
                    self.emit_provider_ok_only(k, l, m_ok, j_wh, None);
                    if self.delayed_cap.is_none() {
                        let mut lc = [0.0; CHANNELS];
                        add_unit(&mut lc, CH_LATE_CAP, m_ok);
                        add_unit(&mut lc, CH_LATE_DELTA, m_ok);
                        self.add(k, l, lc);
                    }
                }
            }
            let _ = retry_bo_sum;
        }
    }

    fn add_webhook(&mut self, k: usize, t_s: f64, amt: f64) {
        if amt <= 0.0 {
            return;
        }
        let mut c = [0.0; CHANNELS];
        add_unit(&mut c, CH_WEBHOOK, amt);
        self.add(k, t_s, c);
    }

    fn emit_ok_known(&mut self, k: usize, l: f64, mass: f64, early: f64, j_wh: usize) {
        let mut c = [0.0; CHANNELS];
        self.add_inline_confirmation(&mut c, mass, early);
        self.add(k, l, c);
        self.emit_provider_ok_only(k, l, mass, j_wh, Some((0.0, early)));
    }

    fn add_inline_confirmation(&self, outcomes: &mut [f64; CHANNELS], mass: f64, early: f64) {
        if self.delayed_cap.is_none() || self.worker_calls.is_none() {
            add_unit(outcomes, CH_CONFIRMED, mass);
            add_unit(outcomes, CH_EARLY, mass * early);
        }
    }

    /// An authorization reply includes its delay after provider completion and its early share.
    fn emit_provider_ok_only(
        &mut self,
        k: usize,
        auth_t_s: f64,
        mass: f64,
        j_wh: usize,
        caller_reply: Option<(f64, f64)>,
    ) {
        let wh_d = self.webhooks.as_ref().map_or(0.0, |wh| wh.delay[j_wh]);
        let wh_m = self.webhooks.as_ref().map_or(0.0, |wh| 1.0 + wh.dup);
        match self.delayed_cap {
            None => {
                let mut c = [0.0; CHANNELS];
                add_unit(&mut c, CH_PAY_CAP, mass);
                self.add(k, auth_t_s, c);
                if wh_m > 0.0 {
                    self.add_webhook(k, auth_t_s + wh_d, mass * wh_m);
                    self.add_worker_followup(k, auth_t_s + wh_d, mass, 0.0, true);
                }
            }
            Some((after_s, auto_void_s)) => {
                if let Some(calls) = &mut self.worker_calls {
                    let delivery = calls.scheduling_delivery.unwrap_or((k, k));
                    let capture = caller_reply
                        .map(|(offset, _)| offset + after_s)
                        .filter(|&offset| offset < auto_void_s);
                    let finish_s = auth_t_s + capture.unwrap_or(auto_void_s);
                    let key = AuthorizationKey {
                        delivery,
                        authorized: k.saturating_add(ticks(auth_t_s, self.dt_s)),
                        reply: caller_reply.map(|(offset, _)| {
                            k.saturating_add(ticks(auth_t_s + offset, self.dt_s))
                        }),
                        finish: k.saturating_add(ticks(finish_s, self.dt_s)),
                        captures: capture.is_some(),
                    };
                    calls.schedule_authorization(
                        key,
                        mass,
                        caller_reply.map_or(0.0, |(_, early)| early),
                    );
                    if key.captures {
                        if let Some(pending) = &mut self.pending_expiry {
                            pending.expect_capture(delivery.1, mass);
                        }
                        if wh_m > 0.0 {
                            self.add_webhook(k, finish_s + wh_d, mass * wh_m);
                            self.add_worker_followup(k, finish_s + wh_d, mass, 0.0, true);
                        }
                    }
                } else if let Some((caller_offset_s, _)) = caller_reply {
                    let cap_offset = caller_offset_s + after_s;
                    if cap_offset < auto_void_s {
                        let t_cap = auth_t_s + cap_offset;
                        let mut c = [0.0; CHANNELS];
                        add_unit(&mut c, CH_PAY_CAP, mass);
                        self.add(k, t_cap, c);
                        if wh_m > 0.0 {
                            self.add_webhook(k, t_cap + wh_d, mass * wh_m);
                        }
                    } else {
                        // Auto-void fires first while order was Confirmed -> capture mismatch!
                        let mut c = [0.0; CHANNELS];
                        add_unit(&mut c, CH_LATE_DELTA, mass);
                        self.add(k, auth_t_s + auto_void_s, c);
                    }
                }
                // If caller never received Authorized, AutoVoid voids cleanly with no Capture and no Refund.
            }
        }
    }

    fn emit_declined(
        &mut self,
        k: usize,
        prov_t: f64,
        restore_t: f64,
        mass: f64,
        j_wh: usize,
        j_la: usize,
    ) {
        let mut cp = [0.0; CHANNELS];
        add_unit(&mut cp, CH_PAY_FAIL, mass);
        self.add(k, prov_t, cp);
        let mut cr = [0.0; CHANNELS];
        add_unit(&mut cr, CH_RESTORED, mass);
        self.add(k, restore_t, cr);
        self.emit_declined_tail(k, prov_t, mass, j_wh, j_la);
    }

    fn emit_declined_unheard(
        &mut self,
        k: usize,
        prov_t: f64,
        mass: f64,
        j_wh: usize,
        j_la: usize,
    ) {
        let mut cp = [0.0; CHANNELS];
        add_unit(&mut cp, CH_PAY_FAIL, mass);
        self.add(k, prov_t, cp);
        self.emit_declined_tail(k, prov_t, mass, j_wh, j_la);
    }

    fn emit_declined_tail(&mut self, k: usize, prov_t: f64, mass: f64, j_wh: usize, j_la: usize) {
        let Some(wh) = self.webhooks else {
            return;
        };
        let wh_d = wh.delay[j_wh];
        let wh_m = 1.0 + wh.dup;
        self.add_webhook(k, prov_t + wh_d, mass * wh_m);
        self.add_worker_followup(k, prov_t + wh_d, 0.0, mass, true);
        if self.worker_calls.is_some() {
            self.emit_worker_late_authorization(k, prov_t, mass, j_wh, j_la);
            return;
        }
        if wh.late_auth_prob > 0.0 {
            let m_la = mass * wh.late_auth_prob;
            let t_cap = prov_t + wh.late_auth_delay[j_la];
            let mut c_cap = [0.0; CHANNELS];
            add_unit(&mut c_cap, CH_PAY_CAP, m_la);
            self.add(k, t_cap, c_cap);
            self.add_webhook(k, t_cap + wh_d, m_la * wh_m);
            // Webhook reaches already-cancelled order -> issues refund -> Refunded webhook
            let t_ref = t_cap + wh_d;
            let mut c_ref = [0.0; CHANNELS];
            add_unit(&mut c_ref, CH_REFUNDED, m_la);
            self.add(k, t_ref, c_ref);
            self.add_webhook(k, t_ref + wh_d, m_la * wh_m);
        }
    }

    fn emit_worker_late_authorization(
        &mut self,
        k: usize,
        declined_at: f64,
        mass: f64,
        j_wh: usize,
        j_late: usize,
    ) {
        let Some(wh) = self.webhooks else { return };
        let captured = mass * wh.late_auth_prob;
        if captured <= 0.0 {
            return;
        }
        let at = declined_at + wh.late_auth_delay[j_late];
        let followup = at + wh.delay[j_wh];
        if let Some(calls) = &mut self.worker_calls {
            let delivery = calls.scheduling_delivery.unwrap_or((k, k));
            let window = calls.webhook_refunds.entry(delivery).or_default();
            window.last_delivery = window
                .last_delivery
                .max(k.saturating_add(ticks(followup, self.dt_s)));
            if self.pending_expiry.is_none() {
                window.cancelled += captured * calls.scheduling_cancelled;
            }
        }
        let mut outcome = [0.0; CHANNELS];
        outcome[CH_PAY_CAP] = captured;
        outcome[CH_LATE_AUTHORIZATION] = captured;
        self.add(k, at, outcome);
        self.add_webhook(k, followup, captured * (1.0 + wh.dup));
        self.add_worker_followup(k, followup, captured, 0.0, true);
    }

    fn emit_pending(
        &mut self,
        k: usize,
        prov_t: f64,
        caller_reply: Option<f64>,
        mass: f64,
        j: usize,
        j_wh: usize,
    ) {
        let mut c = [0.0; CHANNELS];
        add_unit(&mut c, CH_PENDING, mass);
        self.add(k, prov_t, c);

        let Some(pc) = self.pending_cfg else {
            return;
        };
        let j_set = (j * 17 + 3) % PROBES;
        let t_set = prov_t + pc.settle[j_set];
        let ms_f = mass * pc.settle_fail;
        let ms_ok = mass - ms_f;
        let immediate = self.delayed_cap.is_none();
        if self.worker_calls.is_some() {
            if let Some(reply) = caller_reply {
                let mut ack = [0.0; CHANNELS];
                ack[CH_PENDING_ACK] = mass;
                self.add(k, reply, ack);
            }
            let mut settled = [0.0; CHANNELS];
            settled[CH_PAY_FAIL] = ms_f;
            settled[CH_PAY_CAP] = if immediate { ms_ok } else { 0.0 };
            settled[CH_PENDING_SETTLE] = settled[CH_PAY_CAP] + ms_f;
            self.add(k, t_set, settled);
            if !immediate && ms_ok > 0.0 {
                self.emit_provider_ok_only(k, t_set, ms_ok, j_wh, None);
            }
            let captured = settled[CH_PAY_CAP];
            if caller_reply.is_none()
                && self.pending_expiry.is_none()
                && let Some(calls) = &mut self.worker_calls
                && let Some(delivery) = calls.scheduling_delivery
            {
                let close = calls.webhook_refunds.entry(delivery).or_default();
                close.last_delivery = close
                    .last_delivery
                    .max(k.saturating_add(ticks(t_set, self.dt_s)));
            }

            if let Some(wh) = self.webhooks {
                let t_wh = t_set + wh.delay[j_wh];
                self.add_webhook(k, t_wh, (captured + ms_f) * (1.0 + wh.dup));
                self.add_worker_followup(k, t_wh, captured, ms_f, true);
                self.emit_worker_late_authorization(k, t_set, ms_f, j_wh, (j * 11 + 1) % PROBES);
            }
            if let Some(reply) = caller_reply
                && pc.max_checks > 0
            {
                let first = reply + pc.first_after_s;
                let after_first = (t_set - first).max(0.0);
                let index = if after_first == 0.0 {
                    0
                } else {
                    (after_first / pc.interval_s).ceil() as u32
                };
                if index < pc.max_checks {
                    let t_poll = first + f64::from(index) * pc.interval_s;
                    self.add_worker_followup(k, t_poll, captured, ms_f, false);
                }
            }
            return;
        }

        if ms_f > 0.0 {
            let mut cf = [0.0; CHANNELS];
            add_unit(&mut cf, CH_PAY_FAIL, ms_f);
            self.add(k, t_set, cf);
        }
        if ms_ok > 0.0 && immediate {
            let mut co = [0.0; CHANNELS];
            add_unit(&mut co, CH_PAY_CAP, ms_ok);
            self.add(k, t_set, co);
        }

        if let Some(wh) = self.webhooks {
            let wh_d = wh.delay[j_wh];
            let wh_m = 1.0 + wh.dup;
            let t_wh = t_set + wh_d;
            self.add_webhook(k, t_wh, mass * wh_m);
            if ms_f > 0.0 {
                let mut cr = [0.0; CHANNELS];
                add_unit(&mut cr, CH_RESTORED, ms_f);
                self.add(k, t_wh, cr);
            }
            if ms_ok > 0.0 && immediate {
                if let Some(exp) = self.exp
                    && t_wh > exp.window_s
                {
                    let mut ce = [0.0; CHANNELS];
                    add_unit(&mut ce, CH_EXP_ENTER, ms_ok);
                    self.add(k, exp.window_s, ce);
                    let mut cp = [0.0; CHANNELS];
                    if t_set <= exp.window_s {
                        add_unit(&mut cp, CH_PRE_WIN, ms_ok);
                    } else {
                        add_unit(&mut cp, CH_POST_WIN, ms_ok);
                    }
                    self.add(k, t_set, cp);
                } else {
                    let mut cc = [0.0; CHANNELS];
                    add_unit(&mut cc, CH_CONFIRMED, ms_ok);
                    add_unit(&mut cc, CH_EARLY, ms_ok);
                    self.add(k, t_wh, cc);
                }
            }
        } else if caller_reply.is_some() && pc.max_checks > 0 {
            // Find earliest status check poll at `prov_t + first + idx * interval >= t_set`.
            let rel_set = pc.settle[j_set];
            let poll_rel = if rel_set <= pc.first_after_s {
                Some(pc.first_after_s)
            } else if pc.max_checks > 1 && pc.interval_s > 0.0 {
                let idx = ((rel_set - pc.first_after_s) / pc.interval_s).ceil() as u32;
                (idx < pc.max_checks).then_some(pc.first_after_s + f64::from(idx) * pc.interval_s)
            } else {
                None
            };
            if let Some(pr) = poll_rel {
                let t_poll = prov_t + pr;
                if ms_f > 0.0 {
                    let mut cr = [0.0; CHANNELS];
                    add_unit(&mut cr, CH_RESTORED, ms_f);
                    self.add(k, t_poll, cr);
                }
                if ms_ok > 0.0 && immediate {
                    let mut cc = [0.0; CHANNELS];
                    add_unit(&mut cc, CH_CONFIRMED, ms_ok);
                    add_unit(&mut cc, CH_EARLY, ms_ok);
                    self.add(k, t_poll, cc);
                }
            } else if ms_ok > 0.0 && immediate {
                // Status checks stopped before settlement: captured with Pending order -> mismatch.
                let mut lc = [0.0; CHANNELS];
                add_unit(&mut lc, CH_LATE_DELTA, ms_ok);
                add_unit(&mut lc, CH_LATE_CAP, ms_ok);
                self.add(k, t_set, lc);
            }
        } else if ms_ok > 0.0 && immediate {
            let mut lc = [0.0; CHANNELS];
            add_unit(&mut lc, CH_LATE_DELTA, ms_ok);
            add_unit(&mut lc, CH_LATE_CAP, ms_ok);
            self.add(k, t_set, lc);
        }
    }

    fn add_worker_followup(
        &mut self,
        k: usize,
        delay_s: f64,
        confirmed: f64,
        restored: f64,
        webhook: bool,
    ) {
        let at = k.saturating_add(ticks(delay_s, self.dt_s));
        if at < self.horizon
            && let Some(calls) = &mut self.worker_calls
        {
            let delivery = calls.scheduling_delivery.unwrap_or((k, k));
            if webhook {
                if confirmed > 0.0 {
                    calls
                        .followups
                        .entry((at, delivery, Followup::CapturedWebhook))
                        .or_default()
                        .confirmed += confirmed;
                    if self.pending_expiry.is_none() {
                        calls.webhook_refunds.entry(delivery).or_default();
                    }
                }
                if restored > 0.0 {
                    calls
                        .followups
                        .entry((at, delivery, Followup::DeclinedWebhook))
                        .or_default()
                        .restored += restored;
                }
            } else if confirmed + restored > 0.0 {
                let due = calls
                    .followups
                    .entry((at, delivery, Followup::Poll))
                    .or_default();
                due.confirmed += confirmed;
                due.restored += restored;
            }
            if let Some(window) = calls.webhook_refunds.get_mut(&delivery) {
                window.last_delivery = window.last_delivery.max(at);
            }
        }
    }

    fn emit_pending_on_cancelled(
        &mut self,
        k: usize,
        prov_t: f64,
        mass: f64,
        j: usize,
        j_wh: usize,
    ) {
        if self.worker_calls.is_some() {
            self.emit_pending(k, prov_t, None, mass, j, j_wh);
            return;
        }
        let mut c = [0.0; CHANNELS];
        add_unit(&mut c, CH_PENDING, mass);
        self.add(k, prov_t, c);
        let Some(pc) = self.pending_cfg else {
            return;
        };
        let j_set = (j * 17 + 3) % PROBES;
        let t_set = prov_t + pc.settle[j_set];
        let ms_f = mass * pc.settle_fail;
        let ms_ok = mass - ms_f;
        if ms_f > 0.0 {
            let mut cf = [0.0; CHANNELS];
            add_unit(&mut cf, CH_PAY_FAIL, ms_f);
            self.add(k, t_set, cf);
        }
        if ms_ok > 0.0 && self.delayed_cap.is_none() {
            let mut co = [0.0; CHANNELS];
            add_unit(&mut co, CH_PAY_CAP, ms_ok);
            self.add(k, t_set, co);
            if let Some(wh) = self.webhooks {
                let wh_d = wh.delay[j_wh];
                let wh_m = 1.0 + wh.dup;
                self.add_webhook(k, t_set + wh_d, mass * wh_m);
                let mut cref = [0.0; CHANNELS];
                add_unit(&mut cref, CH_REFUNDED, ms_ok);
                self.add(k, t_set + wh_d, cref);
                self.add_webhook(k, t_set + 2.0 * wh_d, ms_ok * wh_m);
            } else {
                let mut lc = [0.0; CHANNELS];
                add_unit(&mut lc, CH_LATE_DELTA, ms_ok);
                add_unit(&mut lc, CH_LATE_CAP, ms_ok);
                self.add(k, t_set, lc);
            }
        }
    }

    fn add(&mut self, k: usize, d_s: f64, mut mass: [f64; CHANNELS]) {
        let at = k.saturating_add(ticks(d_s, self.dt_s));
        if let Some(pending) = &mut self.pending_expiry {
            let expires = std::mem::take(&mut mass[CH_EXP_ENTER]);
            let captured =
                std::mem::take(&mut mass[CH_PRE_WIN]) + std::mem::take(&mut mass[CH_POST_WIN]);
            if let Some(calls) = &self.worker_calls {
                if mass[CH_PAY_CAP] > 0.0 && at < self.horizon {
                    let created = calls.scheduling_delivery.map_or(k, |(_, created)| created);
                    pending.expect_capture(created, mass[CH_PAY_CAP]);
                }
            } else {
                if expires > 0.0 {
                    pending.reserve(k, at, expires);
                }
                if captured > 0.0 && at < self.horizon {
                    pending.schedule_capture(k, at, captured);
                }
            }
        }
        if at < self.horizon {
            if let Some(calls) = &mut self.worker_calls {
                calls.schedule(k, at, &mut mass, self.pending_expiry.is_some());
            }
            self.line.add(k, at, mass);
        }
    }

    fn reply_interrupted(&self, latency_s: f64) -> bool {
        // Legacy late captures are separate events and survive a lost ordinary reply.
        latency_s <= self.deadline_s && self.interruption_s <= latency_s
    }

    /// A D15 retry observes the original provider entry still in flight after a rejected
    /// dispatch or interrupted completion. It returns unknown without a second capture.
    fn status_aware_outage(&self, attempt: usize, j: usize, latency_s: f64) -> Option<(f64, bool)> {
        if self.legacy || (!self.provider_down && self.interruption_s > latency_s) {
            return None;
        }
        let retry = self.retry_bo.get(attempt).map(|backoff| backoff[j]);
        if self.provider_down {
            return Some((retry.unwrap_or(0.0), retry.is_some()));
        }
        let reply_s = retry.map_or(self.deadline_s, |backoff| {
            let retry_at = self.deadline_s + backoff;
            if latency_s <= self.deadline_s {
                retry_at.max(latency_s + 0.001)
            } else {
                retry_at
            }
        });
        Some((reply_s, true))
    }

    /// The outcomes due in tick `k`. Call once per tick, in order, before `start(k, ..)`.
    pub(crate) fn due(&mut self, k: usize) -> PaymentDue {
        if let Some(rl) = &mut self.rate_limit {
            let added = rl.rate_per_s * self.dt_s;
            if self.worker_calls.is_some() {
                // Keep fractional cohort debits, but replenish in whole tokens as the provider does.
                rl.refill += added;
                let ready = super::queue::normalize_order_mass(rl.refill).floor();
                rl.tokens = (rl.tokens + ready).min(rl.cap);
                rl.refill = if rl.tokens == rl.cap {
                    0.0
                } else {
                    (rl.refill - ready).max(0.0)
                };
            } else {
                rl.tokens = (rl.tokens + added).min(rl.cap);
            }
        }
        while let Some(calls) = &mut self.worker_calls {
            if calls
                .rate_retries
                .first_key_value()
                .is_none_or(|(&(at, _, _), _)| at > k)
            {
                break;
            }
            let ((_, attempt, delivery), retry) =
                calls.rate_retries.pop_first().expect("checked due retry");
            calls.scheduling_delivery = Some(delivery);
            calls.scheduling_cancelled = (retry.cancelled / retry.mass).clamp(0.0, 1.0);
            self.admit_attempt(k, attempt, retry.mass, retry.early / retry.mass);
            if let Some(pending) = &mut self.pending_expiry {
                pending.dispatched_rate_retry(delivery.1, retry.mass);
            }
        }
        if let Some(calls) = &mut self.worker_calls {
            calls.scheduling_delivery = None;
            calls.scheduling_cancelled = 0.0;
        }
        for r in 0..self.rl_retry.len() {
            let [m, em] = self.rl_retry[r].take(k);
            if m > 0.0 {
                self.admit_attempt(k, r + 1, m, em / m);
            }
        }

        let mut v = self.line.take(k);
        let (worker_acked, worker_captured_restore) =
            self.worker_calls.as_mut().map_or((0.0, 0.0), |calls| {
                let (acked, restoring) = calls.receive(k, &mut v, self.pending_expiry.as_mut());
                (
                    acked + calls.receive_authorizations(k, &mut v, self.pending_expiry.as_mut()),
                    restoring,
                )
            });
        let mut out = PaymentDue {
            confirmed: v[CH_CONFIRMED],
            early_confirmed: v[CH_EARLY],
            restored: v[CH_RESTORED],
            pay_captured: v[CH_PAY_CAP],
            pay_failed: v[CH_PAY_FAIL],
            pay_timed_out: v[CH_PAY_TO],
            pay_errors: v[CH_PAY_ERR],
            rate_limited: v[CH_RL],
            unknown: v[CH_UNKNOWN],
            pending: v[CH_PENDING],
            refunded: v[CH_REFUNDED],
            replays: v[CH_REPLAY],
            webhooks: v[CH_WEBHOOK],
            late_cap_delta: v[CH_LATE_DELTA],
            late_captured: v[CH_LATE_CAP],
            expired: 0.0,
            expiry_txn: 0.0,
            worker_acked,
            worker_captured_restore,
            system_confirmed: 0.0,
            system_restored: 0.0,
            outage_retries: v[CH_RETRY],
        };
        if let Some(exp) = self.exp
            && let Some(pending) = &mut self.pending_expiry
        {
            let (captured, refunded) = pending.receive(k);
            let scheduled = k > 0 && k.is_multiple_of(exp.interval_ticks);
            let step = match &mut self.expiry_sql {
                Some(sql) => sql.advance(k, scheduled),
                None if scheduled => {
                    pending.select_expiry(k, exp.batch);
                    ExpiryStep::Committed
                }
                None => ExpiryStep::Idle,
            };
            let (mut expired, mut swept_refund) = (0.0, 0.0);
            match step {
                ExpiryStep::Selected => pending.select_expiry(k, exp.batch),
                ExpiryStep::Committed => (expired, swept_refund) = pending.commit_expiry(k),
                ExpiryStep::Interrupted => pending.interrupt_expiry(),
                ExpiryStep::Idle => {}
            }
            out.expired = expired;
            out.expiry_txn = f64::from(expired > 0.0);
            out.late_captured += captured + refunded;
            out.late_cap_delta += captured - swept_refund;
            out.refunded += refunded + swept_refund;
            let refund_webhooks = refunded
                + swept_refund
                + if self.worker_calls.is_some() {
                    v[CH_REFUNDED]
                } else {
                    0.0
                };
            if let Some(wh) = self.webhooks
                && refund_webhooks > 0.0
            {
                let wh_d = wh.delay.iter().sum::<f64>() / PROBES as f64;
                self.add_webhook(k, wh_d, refund_webhooks * (1.0 + wh.dup));
            }
        } else if let Some(exp) = self.exp {
            let expire_enter = v[CH_EXP_ENTER];
            let pre_window_cap = v[CH_PRE_WIN];
            let post_window_cap = v[CH_POST_WIN];
            self.expirable_pending += expire_enter;
            self.pending_captured += pre_window_cap;
            out.late_cap_delta += pre_window_cap;
            if post_window_cap > 0.0 {
                let ref_now = post_window_cap.min(self.cancelled_awaiting_cap);
                self.cancelled_awaiting_cap -= ref_now;
                out.refunded += ref_now;
                let uncancelled = post_window_cap - ref_now;
                self.pending_captured += uncancelled;
                out.late_cap_delta += uncancelled;
                out.late_captured += post_window_cap;
                if let Some(wh) = self.webhooks
                    && ref_now > 0.0
                {
                    let wh_d = wh.delay.iter().sum::<f64>() / PROBES as f64;
                    let wh_m = 1.0 + wh.dup;
                    self.add_webhook(k, wh_d, ref_now * wh_m);
                }
            } else {
                out.late_captured += pre_window_cap;
            }
            let scheduled = k > 0 && k.is_multiple_of(exp.interval_ticks);
            let available = self.expirable_pending.min(exp.batch);
            let swept = match &mut self.expiry_sql {
                Some(sql) => sql.step(k, scheduled, available),
                None if scheduled => available,
                None => 0.0,
            };
            if swept > 0.0 {
                let swept_cap = swept.min(self.pending_captured);
                let awaiting = swept - swept_cap;
                self.expirable_pending -= swept;
                self.pending_captured -= swept_cap;
                self.cancelled_awaiting_cap += awaiting;
                out.expired = swept;
                out.expiry_txn = 1.0;
                out.refunded += swept_cap;
                out.late_cap_delta -= swept_cap;
                if let Some(wh) = self.webhooks
                    && swept_cap > 0.0
                {
                    let wh_d = wh.delay.iter().sum::<f64>() / PROBES as f64;
                    let wh_m = 1.0 + wh.dup;
                    self.add_webhook(k, wh_d, swept_cap * wh_m);
                }
            }
        }
        out
    }

    pub(super) fn due_worker(&mut self, k: usize, online: bool) -> PaymentDue {
        let mut out = self.due(k);
        if let Some(calls) = &mut self.worker_calls {
            let (orders, refunded) = calls.take_followups(k, online, self.pending_expiry.as_mut());
            out.system_confirmed = orders.confirmed;
            out.system_restored = orders.restored;
            out.confirmed += orders.confirmed;
            out.restored += orders.restored;
            out.early_confirmed += orders.confirmed;
            out.late_cap_delta -= orders.confirmed + refunded;
            out.refunded += refunded;
            for (total, delta) in calls.provider_totals.iter_mut().zip([
                &mut out.pay_captured,
                &mut out.pay_failed,
                &mut out.unknown,
                &mut out.refunded,
                &mut out.pay_errors,
                &mut out.replays,
                &mut out.rate_limited,
                &mut out.pending,
                &mut out.webhooks,
            ]) {
                let next = super::queue::normalize_order_mass(*total + *delta);
                *delta = next - *total;
                *total = next;
            }
            self.schedule_refund_webhook(k, refunded);
        }
        out
    }

    pub(super) fn schedule_refund_webhook(&mut self, k: usize, refunded: f64) {
        if let Some(wh) = self.webhooks
            && refunded > 0.0
        {
            let delay = wh.delay.iter().sum::<f64>() / PROBES as f64;
            self.add_webhook(k, delay, refunded * (1.0 + wh.dup));
        }
    }

    pub(crate) fn state_bits(&self, push: &mut impl FnMut(f64)) {
        push(self.expirable_pending);
        push(self.cancelled_awaiting_cap);
        push(self.pending_captured);
        if let Some(sql) = &self.expiry_sql {
            sql.state_bits(push);
        }
        if let Some(pending) = &self.pending_expiry {
            pending.state_bits(push);
        }
        if let Some(calls) = &self.worker_calls {
            for (&(started, created), call) in &calls.active {
                push(started as f64);
                push(created as f64);
                push(call.remaining);
                push(call.captured);
                push(call.failed);
                push(call.claimed.confirmed);
                push(call.claimed.restored);
                push(call.cancelled);
            }
            push(calls.detached.values().sum());
            push(calls.blocked_captures);
            push(calls.restoring_captures);
            push(calls.missing_captures);
            for (key, payment) in &calls.authorizations {
                push(key.delivery.0 as f64);
                push(key.delivery.1 as f64);
                push(key.authorized as f64);
                push(key.reply.map_or(0.0, |reply| (reply + 1) as f64));
                push(key.finish as f64);
                push(f64::from(key.captures));
                push(payment.mass);
                push(payment.early);
                push(payment.settling);
                push(payment.committed);
                push(payment.cancelled);
                push(f64::from(payment.finished));
            }
            for total in calls.provider_totals {
                push(total);
            }
            for orders in calls.unresolved.values() {
                push(orders.confirmed);
                push(orders.restored);
            }
            for (&(due, (started, created), signal), orders) in &calls.followups {
                push(due as f64);
                push(started as f64);
                push(created as f64);
                push(signal as u8 as f64);
                push(orders.confirmed);
                push(orders.restored);
            }
            for (&(started, created), refund) in &calls.webhook_refunds {
                push(started as f64);
                push(created as f64);
                push(refund.last_delivery as f64);
                push(refund.cancelled);
                push(refund.committed);
                push(refund.captured);
                push(refund.late_available);
            }
            for (&(due, attempt, (started, created)), retry) in &calls.rate_retries {
                push(due as f64);
                push(attempt as f64);
                push(started as f64);
                push(created as f64);
                push(retry.mass);
                push(retry.early);
                push(retry.cancelled);
            }
        }
        push(self.rl_hold_add_s);
        if let Some(rl) = self.rate_limit {
            push(rl.tokens);
            if self.worker_calls.is_some() {
                push(rl.refill);
            }
        }
    }

    /// Emits probe `j`'s synchronous caller outcomes and returns `(confirm_w, restore_w, hold_s)`.
    fn probe_summary(
        &self,
        j: usize,
        t_confirm: f64,
        t_restore: f64,
        mut push: Option<&mut dyn FnMut(Outcome, f64, f64)>,
    ) -> (f64, f64, f64) {
        let l = self.lat[j] + self.chaos_delay_s + self.fault_delay_s;
        let extra = self.rl_hold_add_s;
        let fail_eff = (self.fail + self.chaos_fail_prob).min(1.0);
        let p_err = self.err;
        let p_decl = (1.0 - p_err) * fail_eff;
        let p_pend = (1.0 - p_err) * (1.0 - fail_eff) * self.pending_p;
        let p_ok = (1.0 - p_err) * (1.0 - fail_eff) * (1.0 - self.pending_p);
        let bo_sum: f64 = self.retry_bo_means.iter().sum();
        let bo1 = self.retry_bo_means.first().copied().unwrap_or(0.0);

        let mut emit = |o: Outcome, w: f64, t: f64| {
            if w > 0.0
                && let Some(ref mut cb) = push
            {
                cb(o, w, t);
            }
        };

        if let Some((finish_s, timed_out)) = self.status_aware_outage(0, (j * 7 + 3) % PROBES, l) {
            if self.has_expiry && timed_out {
                emit(Outcome::Pending, 1.0, finish_s);
                (0.0, 0.0, finish_s)
            } else {
                emit(Outcome::PaymentFailed, 1.0, finish_s + t_restore);
                (0.0, 1.0, finish_s)
            }
        } else if self.provider_down {
            emit(Outcome::PaymentFailed, 1.0, t_restore);
            (0.0, 1.0, 0.0)
        } else if self.reply_interrupted(l) {
            if self.has_expiry {
                emit(Outcome::Pending, 1.0, l);
                (0.0, 0.0, l)
            } else {
                emit(Outcome::PaymentFailed, 1.0, l + t_restore);
                (0.0, 1.0, l)
            }
        } else if l <= self.deadline_s {
            let mut cw = 0.0;
            let mut rw = 0.0;
            let mut hold = extra;

            let p_known = p_ok * (1.0 - self.unknown);
            if p_known > 0.0 {
                cw += p_known;
                hold += p_known * l;
                emit(Outcome::Ok, p_known, l + extra + t_confirm);
            }

            let p_unk = p_ok * self.unknown;
            if p_unk > 0.0 {
                if self.max_attempts >= 2 {
                    let t_r = (self.deadline_s + bo1).max(l + 0.001);
                    cw += p_unk;
                    hold += p_unk * t_r;
                    emit(Outcome::Ok, p_unk, t_r + extra + t_confirm);
                } else if self.has_expiry {
                    hold += p_unk * self.deadline_s;
                    emit(Outcome::Pending, p_unk, self.deadline_s + extra);
                } else {
                    rw += p_unk;
                    hold += p_unk * self.deadline_s;
                    emit(
                        Outcome::PaymentFailed,
                        p_unk,
                        self.deadline_s + extra + t_restore,
                    );
                }
            }

            if p_pend > 0.0 {
                hold += p_pend * l;
                emit(Outcome::Pending, p_pend, l + extra);
            }

            if p_decl > 0.0 {
                rw += p_decl;
                hold += p_decl * l;
                emit(Outcome::PaymentFailed, p_decl, l + extra + t_restore);
            }

            if p_err > 0.0 {
                let t_e = l + bo_sum;
                rw += p_err;
                hold += p_err * t_e;
                emit(Outcome::PaymentFailed, p_err, t_e + extra + t_restore);
            }

            (cw, rw, hold)
        } else if self.max_attempts >= 2 {
            let t_r = self.deadline_s + bo1;
            if t_r >= l {
                let bo_after: f64 = self.retry_bo_means.iter().skip(1).sum();
                if p_ok > 0.0 {
                    emit(Outcome::Ok, p_ok, t_r + extra + t_confirm);
                }
                if p_pend > 0.0 {
                    emit(Outcome::Pending, p_pend, t_r + extra);
                }
                if p_decl > 0.0 {
                    emit(Outcome::PaymentFailed, p_decl, t_r + extra + t_restore);
                }
                if p_err > 0.0 {
                    emit(
                        Outcome::PaymentFailed,
                        p_err,
                        t_r + bo_after + extra + t_restore,
                    );
                }
                let hold = extra + t_r + p_err * bo_after;
                (p_ok, p_decl + p_err, hold)
            } else {
                emit(Outcome::PaymentFailed, 1.0, t_r + extra + t_restore);
                (0.0, 1.0, extra + t_r)
            }
        } else if self.has_expiry {
            emit(Outcome::Pending, 1.0, self.deadline_s + extra);
            (0.0, 0.0, self.deadline_s + extra)
        } else {
            emit(
                Outcome::PaymentFailed,
                1.0,
                self.deadline_s + extra + t_restore,
            );
            (0.0, 1.0, self.deadline_s + extra)
        }
    }

    pub(crate) fn push_probe_outcomes(
        &self,
        j: usize,
        t_confirm: f64,
        t_restore: f64,
        mut push: impl FnMut(Outcome, f64, f64),
    ) {
        self.probe_summary(j, t_confirm, t_restore, Some(&mut push));
    }

    /// `E[hold]` (s): how long the payment call + any synchronous retries hold the caller slot.
    pub(crate) fn mean_held_s(&self) -> f64 {
        (0..PROBES)
            .map(|j| self.probe_summary(j, 0.0, 0.0, None).2)
            .sum::<f64>()
            / PROBES as f64
    }

    /// The share of calls that synchronously confirm on the caller thread.
    pub(crate) fn confirm_share(&self) -> f64 {
        (0..PROBES)
            .map(|j| self.probe_summary(j, 0.0, 0.0, None).0)
            .sum::<f64>()
            / PROBES as f64
    }

    /// The share of calls that synchronously restore on the caller thread.
    pub(crate) fn sync_restore_share(&self) -> f64 {
        (0..PROBES)
            .map(|j| self.probe_summary(j, 0.0, 0.0, None).1)
            .sum::<f64>()
            / PROBES as f64
    }
}

/// The share of resend-delay probes shorter than the purchase transaction `txn_s`: the two
/// purchases overlap, so a naive per-user count misses the first order (F10).
pub(crate) fn overlap(delays_s: &[f64; PROBES], txn_s: f64) -> f64 {
    delays_s.iter().filter(|&&d| d < txn_s).count() as f64 / PROBES as f64
}

#[cfg(test)]
mod tests {
    use super::*;
    use failcraft_schema::{Backoff, Dist};

    fn no_retry() -> RetryPolicy {
        RetryPolicy {
            max_attempts: 1,
            backoff: Backoff::None {},
        }
    }

    fn cfg(latency_ns: u64, fail_prob: f64, timeout_ms: u32) -> PaymentConfig {
        serde_json::from_value(serde_json::json!({
            "latency": {"kind": "constant", "ns": latency_ns},
            "fail_prob": fail_prob,
            "timeout_ms": timeout_ms
        }))
        .unwrap()
    }

    fn sum(due: &[PaymentDue]) -> PaymentDue {
        due.iter().fold(PaymentDue::default(), |a, d| PaymentDue {
            confirmed: a.confirmed + d.confirmed,
            early_confirmed: a.early_confirmed + d.early_confirmed,
            restored: a.restored + d.restored,
            pay_captured: a.pay_captured + d.pay_captured,
            pay_failed: a.pay_failed + d.pay_failed,
            pay_timed_out: a.pay_timed_out + d.pay_timed_out,
            pay_errors: a.pay_errors + d.pay_errors,
            rate_limited: a.rate_limited + d.rate_limited,
            unknown: a.unknown + d.unknown,
            pending: a.pending + d.pending,
            refunded: a.refunded + d.refunded,
            replays: a.replays + d.replays,
            webhooks: a.webhooks + d.webhooks,
            late_cap_delta: a.late_cap_delta + d.late_cap_delta,
            late_captured: a.late_captured + d.late_captured,
            expired: a.expired + d.expired,
            expiry_txn: a.expiry_txn + d.expiry_txn,
            worker_acked: a.worker_acked + d.worker_acked,
            worker_captured_restore: a.worker_captured_restore + d.worker_captured_restore,
            system_confirmed: a.system_confirmed + d.system_confirmed,
            system_restored: a.system_restored + d.system_restored,
            outage_retries: a.outage_retries + d.outage_retries,
        })
    }

    #[test]
    fn in_time_calls_fail_or_capture_after_the_latency() {
        // 10 ms at 1 ms ticks: everything is due at tick 10
        let mut s = PaymentStage::new(
            &cfg(10_000_000, 0.2, 2_000),
            900_000,
            &no_retry(),
            None,
            0.001,
            100,
        );
        s.start(0, 10.0, 0.5);
        let due: Vec<PaymentDue> = (0..100).map(|k| s.due(k)).collect();
        assert!(
            due.iter()
                .enumerate()
                .all(|(k, d)| k == 10 || *d == PaymentDue::default())
        );
        let d = due[10];
        let close = |a: f64, b: f64| assert!((a - b).abs() <= 1e-12, "{a} vs {b}");
        close(d.confirmed, 8.0);
        close(d.pay_captured, 8.0);
        close(d.early_confirmed, 4.0);
        close(d.restored, 2.0);
        close(d.pay_failed, 2.0);
        assert_eq!((d.pay_timed_out, d.late_captured), (0.0, 0.0));
        close(s.mean_held_s(), 0.01);
        close(s.confirm_share(), 0.8);
    }

    #[test]
    fn late_answers_time_out_then_capture_late() {
        // answers at 100 ms, gives up at 50 ms
        let mut s = PaymentStage::new(
            &cfg(100_000_000, 0.25, 50),
            900_000,
            &no_retry(),
            None,
            0.001,
            1_000,
        );
        // a tick takes what is due before it starts new calls
        let mut due: Vec<PaymentDue> = (0..=3).map(|k| s.due(k)).collect();
        s.start(3, 4.0, 1.0);
        due.extend((4..1_000).map(|k| s.due(k)));
        assert_eq!(due[53].restored, 4.0);
        assert_eq!(due[53].pay_timed_out, 4.0);
        assert_eq!(due[103].late_captured, 3.0);
        let t = sum(&due);
        assert_eq!(
            (t.confirmed, t.pay_failed, t.restored, t.late_captured),
            (0.0, 1.0, 4.0, 3.0)
        );
        assert_eq!(s.confirm_share(), 0.0);
        assert!((s.mean_held_s() - 0.05).abs() <= 1e-15);
    }

    #[test]
    fn the_payment_window_caps_the_deadline() {
        let mut s = PaymentStage::new(
            &cfg(100_000_000, 0.0, 5_000),
            20,
            &no_retry(),
            None,
            0.001,
            1_000,
        );
        assert_eq!(s.deadline_s, 0.02);
        s.start(0, 1.0, 0.0);
        assert_eq!(s.due(20).restored, 1.0);
    }

    #[test]
    fn mass_past_the_horizon_is_dropped() {
        let mut s = PaymentStage::new(
            &cfg(100_000_000, 0.0, 50),
            900_000,
            &no_retry(),
            None,
            0.001,
            80,
        );
        s.start(0, 1.0, 0.0);
        let t = sum(&(0..80).map(|k| s.due(k)).collect::<Vec<_>>());
        assert_eq!((t.restored, t.late_captured), (1.0, 0.0));
    }

    #[test]
    fn spread_latency_splits_at_the_deadline() {
        let c = PaymentConfig {
            latency: Dist::Uniform {
                min_ns: 0,
                max_ns: 100_000_000,
            },
            ..cfg(0, 0.0, 50)
        };
        let s = PaymentStage::new(&c, 900_000, &no_retry(), None, 0.001, 1_000);
        // probes (j + 0.5)/32 of 100 ms: 16 of 32 are within 50 ms
        assert_eq!(s.confirm_share(), 0.5);
    }

    #[test]
    fn d15_stored_500_replays_until_retries_exhaust() {
        let c = PaymentConfig {
            error_prob: 1.0,
            ..cfg(10_000_000, 0.0, 2_000)
        };
        let r = RetryPolicy {
            max_attempts: 3,
            backoff: Backoff::Fixed { ms: 10 },
        };
        let mut s = PaymentStage::new(&c, 900_000, &r, None, 0.001, 200);
        s.start(0, 10.0, 0.0);
        let t = sum(&(0..200).map(|k| s.due(k)).collect::<Vec<_>>());
        let close = |a: f64, b: f64| assert!((a - b).abs() <= 1e-9, "{a} vs {b}");
        close(t.pay_errors, 10.0);
        close(t.replays, 20.0);
        close(t.restored, 10.0);
        close(t.pay_failed, 0.0);
        close(t.late_cap_delta, 0.0);
    }

    #[test]
    fn d15_delayed_capture_voids_on_timeout_without_refund() {
        let c = PaymentConfig {
            capture: Capture::Delayed {
                after_ms: 500,
                auto_void_ms: 1000,
            },
            ..cfg(100_000_000, 0.0, 50)
        };
        let mut s = PaymentStage::new(&c, 900_000, &no_retry(), None, 0.001, 2_000);
        s.start(0, 10.0, 0.0);
        let t = sum(&(0..2_000).map(|k| s.due(k)).collect::<Vec<_>>());
        let close = |a: f64, b: f64| assert!((a - b).abs() <= 1e-9, "{a} vs {b}");
        close(t.restored, 10.0);
        close(t.pay_captured, 0.0);
        close(t.refunded, 0.0);
        close(t.late_cap_delta, 0.0);
    }

    #[test]
    fn overlap_counts_shorter_delays() {
        let d: [f64; PROBES] = std::array::from_fn(|j| j as f64 * 0.001);
        assert_eq!(overlap(&d, 0.0), 0.0);
        assert_eq!(overlap(&d, 0.0045), 5.0 / 32.0);
        assert_eq!(overlap(&[0.001; PROBES], 0.0039), 1.0);
        assert_eq!(overlap(&[5.0; PROBES], 0.0039), 0.0);
    }
}
