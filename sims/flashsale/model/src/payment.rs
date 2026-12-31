//! D14/D15: payments on the fakepay provider (`fakepay::Provider`, one per payment box, keyed
//! by order id). A payment whose box has every D15 knob at its default and whose caller has no
//! `payment_retry` takes the P2a path: P2a's events (`PaymentDone`, `PaymentDeadline`,
//! `LateCapture`) and draws, so P2a goldens stay byte-identical (D1). Every other payment runs
//! the D15 flows on events 20–26: stored 500s and 429s retried with the same key, dropped
//! replies retried after the timeout, pending answers settled by webhooks or status checks,
//! late authorizations, delayed capture with auto-void, and refunds. Webhooks and status-check
//! results settle the order as system attempts on the caller's threads (`system_attempt`).

use failcraft_engine_core::{Ctx, SampleNs, Xoshiro256PlusPlus, unit_f64};
use failcraft_schema::{
    AbortReason, Capture, PaymentConfig, PaymentEvent, PendingMode, RetryPolicy, Webhooks, no_retry,
};

use crate::entities::{Ev, EvKind, NONE, OrderStatus, Outcome, TxnKind};
use crate::fakepay::{Completion, Draws, PayReq, PayStatus, Probs, Provider, Reply, Start};
use crate::k8s::chaos::{LinkHop, LinkVerdict};
use crate::metrics;
use crate::model::{Event, FlashSale, MS};
use crate::nosql::ItemBuckets;
use crate::sql::Effect;

/// Who pays for an order and hears how it ended: a checkout attempt (sync), a worker job
/// (Task 17) or a system box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Caller {
    Attempt(u32),
    Job(u32),
    System(u16),
}

/// How a payment ended for its caller (D15).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PayResult {
    Captured,
    /// Delayed capture: confirm; the capture call follows `after_ms` later.
    Authorized,
    Declined,
    /// Stored 500s or 429s until `payment_retry` ran out.
    Failed,
    /// The order stays pending until a webhook or a status check settles it.
    Pending,
    /// No reply (a timeout, a dropped reply, a key still in flight) and no retries left: the
    /// provider may still capture.
    Unknown,
}

/// A payment box: its stream (`box/{id}/pay`), provider and `rate_limit_per_s` token bucket.
pub(crate) struct PayBox {
    pub stream: Xoshiro256PlusPlus,
    pub provider: Provider,
    pub bucket: Option<ItemBuckets>,
}

impl PayBox {
    pub(crate) fn new(stream: Xoshiro256PlusPlus, cfg: &PaymentConfig, keys: usize) -> PayBox {
        PayBox {
            stream,
            provider: Provider::with_capacity(keys),
            bucket: (cfg.rate_limit_per_s > 0).then(|| ItemBuckets::new(1, cfg.rate_limit_per_s)),
        }
    }
}

/// One caller's payment of one order; every call uses the order's provider key.
pub(crate) struct Payment {
    pub order: u32,
    pub caller: Caller,
    /// Index into `topo.payments`.
    pub pay: usize,
    /// The current call, 1-based.
    pub n: u32,
    /// When call `n` started.
    pub provider_started_ns: u64,
    /// The draws of the call that created the provider entry.
    pub draws: Draws,
    /// The caller waits for call `n`'s reply (an in-time call that created the entry).
    pub waiting: bool,
    /// D15: the pending payment settles declined.
    pub settle_fail: bool,
    /// D18: worker index when started by a worker job (kept after the job finishes).
    pub worker: Option<u16>,
    /// The current call holds an activity slot of its saga.
    pub slot_held: bool,
}

/// One `order_saga`'s worker: activity slots in use and the Pay attempts queued for one.
#[derive(Default)]
pub(crate) struct SagaSlots {
    pub busy: u32,
    pub queue: std::collections::VecDeque<u32>,
}

/// A draw that was not taken: never below a probability.
const NOT_DRAWN: f64 = 1.0;
const NO_DRAWS: Draws = Draws {
    u_error: NOT_DRAWN,
    u_decline: NOT_DRAWN,
    u_unknown: NOT_DRAWN,
    u_pending: NOT_DRAWN,
};
/// Webhook `copy` = the event's index here × 2, plus 1 for the duplicate.
const EVENTS: [PaymentEvent; 3] = [
    PaymentEvent::Captured,
    PaymentEvent::Declined,
    PaymentEvent::Refunded,
];

/// D1: every D15 knob at its default and no payment retries.
pub(crate) fn p2a_path(cfg: &PaymentConfig, retry: &RetryPolicy) -> bool {
    cfg.error_prob == 0.0
        && cfg.unknown_outcome_prob == 0.0
        && cfg.rate_limit_per_s == 0
        && cfg.capture == Capture::default()
        && cfg.pending == PendingMode::default()
        && cfg.webhooks == Webhooks::default()
        && *retry == no_retry()
}

fn probs(cfg: &PaymentConfig) -> Probs {
    Probs {
        error: cfg.error_prob,
        decline: cfg.fail_prob,
        unknown: cfg.unknown_outcome_prob,
        pending: match cfg.pending {
            PendingMode::On { prob, .. } => prob,
            PendingMode::Off {} => 0.0,
        },
        manual: matches!(cfg.capture, Capture::Delayed { .. }),
    }
}

impl FlashSale {
    /// Pays `order` for `caller` (D15). The result comes back as `Effect::PayResult`; on the
    /// P2a path through P2a's events.
    pub(crate) fn pay(&mut self, ctx: &mut Ctx<Event>, caller: Caller, order: u32) {
        let (pay, p2a, worker) = match caller {
            Caller::Attempt(a) => {
                let co = &self.topo.checkouts[self.locate(a).0];
                let pay = co.payment.expect("a pending order needs a payment link");
                let slots = co
                    .saga
                    .is_some_and(|g| self.topo.sagas[g].cfg.slots.is_some());
                let p2a = !slots && p2a_path(&self.topo.payments[pay].1, &co.payment_retry);
                (pay, Some((a, p2a)), None)
            }
            Caller::Job(j) => {
                let w = self.jobs.get(j).worker;
                let pay = self.topo.workers[usize::from(w)]
                    .payment
                    .expect("a worker paying needs a payment link");
                (pay, None, Some(w))
            }
            Caller::System(_) => unreachable!("system boxes never start payments"),
        };
        let p = self.payments.len() as u32;
        self.payments.push(Payment {
            order,
            caller,
            pay,
            n: 0,
            provider_started_ns: 0,
            draws: NO_DRAWS,
            waiting: false,
            settle_fail: false,
            worker,
            slot_held: false,
        });
        self.orders[order as usize].payment = p;
        match p2a {
            Some((a, true)) => self.start_payment(ctx, a, p),
            _ => self.call(ctx, p),
        }
    }

    /// P2a D4, the P2a path: one call whose draws come from the payment box's stream, failure
    /// first. A reply later than the deadline is a timeout, and a successful one still captures.
    fn start_payment(&mut self, ctx: &mut Ctx<Event>, a: u32, p: u32) {
        let req = self.pay_req(p);
        let pm = &mut self.payments[p as usize];
        pm.n = 1;
        let (order, pay) = (pm.order, pm.pay);
        let deadline = self.deadline_ns(pay);
        let delay = match self.link_verdict(LinkHop::PaymentProvider, ctx.now().as_ns()) {
            LinkVerdict::Pass => 0,
            LinkVerdict::Delay(ns) => ns,
            LinkVerdict::Lost => {
                ctx.schedule_in(deadline, Event::PaymentDeadline { attempt: a });
                return;
            }
            LinkVerdict::Reset => {
                self.finish(ctx, p, PayResult::Failed);
                return;
            }
        };
        let now = ctx.now().as_ns();
        self.attempts[a as usize].pay_started_ns = now;
        let (cfg, b) = (&self.topo.payments[pay].1, &mut self.pay_boxes[pay]);
        let u_decline = unit_f64(&mut b.stream);
        let raw_latency = cfg.latency.sample_ns(&mut b.stream);
        b.provider.start(order, req);
        self.payments[p as usize].draws = Draws {
            u_decline,
            ..NO_DRAWS
        };
        let pay_box = self.topo.payments[pay].0;
        if self.faults.is_down(pay_box) {
            self.pay.failed += 1;
            self.pay_count(ctx, pay, metrics::FAILED);
            self.pay_event(ctx, order, EvKind::PaymentFailed);
            self.attempts[a as usize].pay_failed = true;
            self.compensate(ctx, a, TxnKind::Restore);
            return;
        }
        let paused = self.faults.pause_left(pay_box, now);
        let extra = self.faults.extra_ns(pay_box, now);
        let latency = raw_latency.saturating_add(delay).saturating_add(extra);
        let drain = self.sends_end_ns != u64::MAX;
        let failed = u_decline < cfg.fail_prob;
        self.attempts[a as usize].pay_failed = failed;
        let done = if latency <= deadline {
            Some(Event::PaymentDone { attempt: a })
        } else {
            ctx.schedule_in(deadline, Event::PaymentDeadline { attempt: a });
            (!failed).then_some(Event::LateCapture { order })
        };
        if let Some(ev) = done {
            ctx.schedule_in(latency, ev);
            self.faults.hold(drain, ev, now, latency, paused);
        }
    }

    /// The P2a path's reply: a capture confirms, a decline restores.
    pub(crate) fn payment_done(&mut self, ctx: &mut Ctx<Event>, a: u32) {
        let pay = self.payments[self.payment_of(a) as usize].pay;
        let pay_box = self.topo.payments[pay].0;
        if self
            .faults
            .killed_since(pay_box, self.attempts[a as usize].pay_started_ns)
        {
            self.payment_deadline(ctx, a);
            return;
        }
        self.complete(ctx, self.payment_of(a));
        if self.attempts[a as usize].killed {
            return;
        }
        let phase = if self.attempts[a as usize].pay_failed {
            TxnKind::Restore
        } else {
            TxnKind::Confirm
        };
        self.compensate(ctx, a, phase);
    }

    /// The P2a path's timeout. A late decline has no event of its own, so the provider
    /// finishes it now, unheard.
    pub(crate) fn payment_deadline(&mut self, ctx: &mut Ctx<Event>, a: u32) {
        if self.attempts[a as usize].pay_failed {
            let pm = &self.payments[self.payment_of(a) as usize];
            let (order, draws) = (pm.order, pm.draws);
            let probs = probs(&self.topo.payments[pm.pay].1);
            self.pay_boxes[pm.pay]
                .provider
                .complete(order, draws, probs);
        }
        if !self.attempts[a as usize].killed {
            self.payment_timeout(ctx, a);
        }
    }

    /// The P2a path: the provider captured after the checkout gave up, so this money has no
    /// order (the order is cancelled or being cancelled).
    pub(crate) fn late_capture(&mut self, ctx: &mut Ctx<Event>, order: u32) {
        self.pay.late_captures += 1;
        self.complete(ctx, self.orders[order as usize].payment);
    }

    /// The saga with an activity-slot limit that runs payment `p`, and the limit.
    fn saga_of(&self, p: u32) -> Option<(usize, u32)> {
        let Caller::Attempt(a) = self.payments[p as usize].caller else {
            return None;
        };
        let g = self.topo.checkouts[self.locate(a).0].saga?;
        self.topo.sagas[g].cfg.slots.map(|n| (g, n))
    }

    fn saga_gauges(&self, ctx: &mut Ctx<Event>, g: usize) {
        if let Some([backlog, busy]) = self.hd().saga_queues[g] {
            let s = &self.saga_slots[g];
            ctx.metrics.set_gauge(backlog, s.queue.len() as f64);
            ctx.metrics.set_gauge(busy, f64::from(s.busy));
        }
    }

    /// Takes an activity slot for a call of `p`; without one the attempt waits in the saga's
    /// task queue (schedule-to-start latency) and `false` comes back.
    fn acquire_slot(&mut self, ctx: &mut Ctx<Event>, p: u32) -> bool {
        let Some((g, slots)) = self.saga_of(p) else {
            return true;
        };
        if self.payments[p as usize].slot_held {
            return true;
        }
        let s = &mut self.saga_slots[g];
        let granted = s.busy < slots;
        if granted {
            s.busy += 1;
            self.payments[p as usize].slot_held = true;
        } else {
            s.queue.push_back(p);
        }
        self.saga_gauges(ctx, g);
        granted
    }

    /// Frees the slot of `p`'s attempt, if it holds one, for the next queued attempt.
    fn release_slot(&mut self, ctx: &mut Ctx<Event>, p: u32) {
        if !self.payments[p as usize].slot_held {
            return;
        }
        let (g, _) = self.saga_of(p).expect("a held slot has a saga");
        self.payments[p as usize].slot_held = false;
        let s = &mut self.saga_slots[g];
        s.busy -= 1;
        if let Some(next) = s.queue.pop_front() {
            // handed over by an event, not a call, so a run of instant failures cannot recurse
            s.busy += 1;
            self.payments[next as usize].slot_held = true;
            ctx.schedule_in(0, Event::SagaSlotStart { payment: next });
        }
        self.saga_gauges(ctx, g);
    }

    pub(crate) fn saga_slot_free(&mut self, ctx: &mut Ctx<Event>, p: u32, n: u32) {
        if self.payments[p as usize].n == n {
            self.release_slot(ctx, p);
        }
    }

    pub(crate) fn saga_slot_start(&mut self, ctx: &mut Ctx<Event>, p: u32) {
        self.call(ctx, p);
    }

    /// Call `n + 1` of payment `p`. A known key replays its stored reply (a 409 while still in
    /// flight, which is not retried); a new key may hit the rate limit (a 429, never stored);
    /// otherwise the provider answers after a `latency` sample, and a caller whose timeout comes
    /// first stops waiting.
    fn call(&mut self, ctx: &mut Ctx<Event>, p: u32) {
        if !self.acquire_slot(ctx, p) {
            return;
        }
        let now = ctx.now().as_ns();
        let req = self.pay_req(p);
        let pm = &mut self.payments[p as usize];
        pm.n += 1;
        let (order, pay, n) = (pm.order, pm.pay, pm.n);
        let deadline = self.deadline_ns(pay);
        let delay = match self.link_verdict(LinkHop::PaymentProvider, now) {
            LinkVerdict::Pass => 0,
            LinkVerdict::Delay(ns) => ns,
            LinkVerdict::Lost => {
                self.retry_after(ctx, p, deadline, PayResult::Unknown);
                return;
            }
            LinkVerdict::Reset => {
                self.retry_after(ctx, p, 0, PayResult::Failed);
                return;
            }
        };
        let b = &mut self.pay_boxes[pay];
        if b.provider.contains(order) {
            match b.provider.start(order, req) {
                Start::Replay(r) => {
                    self.pay_count(ctx, pay, metrics::REPLAY);
                    self.reply(ctx, p, r);
                }
                _ => self.finish(ctx, p, PayResult::Unknown),
            }
            return;
        }
        if let Some(bucket) = &mut b.bucket
            && !bucket.take(0, now)
        {
            self.pay.rate_limited += 1;
            self.pay_count(ctx, pay, metrics::RATE_LIMITED);
            self.retry_after(ctx, p, 0, PayResult::Failed);
            return;
        }
        b.provider.start(order, req);
        // D14: P2a's draw order (decline, latency), then each D15 draw only with its knob on
        let (cfg, s) = (&self.topo.payments[pay].1, &mut b.stream);
        let u_decline = unit_f64(s);
        let raw_latency = cfg.latency.sample_ns(s);
        let mut draw = |on: bool| if on { unit_f64(s) } else { NOT_DRAWN };
        let draws = Draws {
            u_decline,
            u_error: draw(cfg.error_prob > 0.0),
            u_unknown: draw(cfg.unknown_outcome_prob > 0.0),
            u_pending: draw(matches!(cfg.pending, PendingMode::On { .. })),
        };
        let pay_box = self.topo.payments[pay].0;
        if self.faults.is_down(pay_box) {
            self.payments[p as usize].draws = draws;
            self.pay.failed += 1;
            self.pay_count(ctx, pay, metrics::FAILED);
            self.pay_event(ctx, order, EvKind::PaymentFailed);
            self.retry_after(ctx, p, 0, PayResult::Failed);
            return;
        }
        let paused = self.faults.pause_left(pay_box, now);
        let extra = self.faults.extra_ns(pay_box, now);
        let latency = raw_latency.saturating_add(delay).saturating_add(extra);
        let drain = self.sends_end_ns != u64::MAX;
        let pm = &mut self.payments[p as usize];
        pm.draws = draws;
        // A later attempt can see this provider request still running, but it cannot
        // change when the original provider call crossed a fault.
        pm.provider_started_ns = now;
        pm.waiting = latency <= deadline;
        let ev = Event::PayDone { payment: p, n };
        ctx.schedule_in(latency, ev);
        self.faults.hold(drain, ev, now, latency, paused);
        if latency > deadline {
            self.retry_after(ctx, p, deadline, PayResult::Unknown);
        }
    }

    /// The provider finishes the call that created payment `p`'s entry. Its caller hears the
    /// reply only if it still waits for call `n`; a dropped reply makes it wait out its timeout.
    pub(crate) fn pay_done(&mut self, ctx: &mut Ctx<Event>, p: u32, n: u32) {
        let (started, pay) = {
            let pm = &self.payments[p as usize];
            (pm.provider_started_ns, pm.pay)
        };
        let pay_box = self.topo.payments[pay].0;
        let killed = self.faults.killed_since(pay_box, started);
        let c = if killed {
            Completion::NoResponse
        } else {
            self.complete(ctx, p)
        };
        let pm = &mut self.payments[p as usize];
        if !(pm.waiting && pm.n == n) {
            return;
        }
        pm.waiting = false;
        let (started, pay) = (pm.provider_started_ns, pm.pay);
        match c {
            Completion::Reply(r) => self.reply(ctx, p, r),
            Completion::NoResponse => {
                let timeout_end = started + self.deadline_ns(pay);
                let wait = timeout_end.saturating_sub(ctx.now().as_ns());
                self.retry_after(ctx, p, wait, PayResult::Unknown);
            }
        }
    }

    /// The caller's timer for call `n` ran out: call again, or (no attempts left: the timer
    /// was a timeout's) give up.
    pub(crate) fn pay_retry(&mut self, ctx: &mut Ctx<Event>, p: u32, n: u32) {
        let pm = &self.payments[p as usize];
        if pm.n != n {
            return;
        }
        if n < self.max_pay_attempts(pm.caller) {
            if let Caller::Attempt(a) = pm.caller
                && let Some(g) = self.topo.checkouts[self.locate(a).0].saga
            {
                ctx.metrics.inc(self.hd().sagas[g][0], 1);
            }
            self.call(ctx, p);
        } else {
            self.finish(ctx, p, PayResult::Unknown);
        }
    }

    /// What the caller makes of a reply: the stored status, replays included (a 500 is retried).
    fn reply(&mut self, ctx: &mut Ctx<Event>, p: u32, r: Reply) {
        self.release_slot(ctx, p);
        let result = match r.status {
            Some(PayStatus::Captured) => PayResult::Captured,
            Some(PayStatus::Authorized) => PayResult::Authorized,
            Some(PayStatus::Pending) => PayResult::Pending,
            Some(PayStatus::Declined) => PayResult::Declined,
            _ => return self.retry_after(ctx, p, 0, PayResult::Failed),
        };
        self.finish(ctx, p, result);
    }

    /// The caller is done with call `n` once `wait_ns` from now is over, without an answer it
    /// accepts: it calls again after its backoff, at least 1 ms from now (so instant replies
    /// cannot spin at one instant), or with no attempts left ends with `last` then.
    fn retry_after(&mut self, ctx: &mut Ctx<Event>, p: u32, wait_ns: u64, last: PayResult) {
        let (caller, n) = (
            self.payments[p as usize].caller,
            self.payments[p as usize].n,
        );
        // the attempt holds its slot until the caller stops waiting for it
        if wait_ns == 0 {
            self.release_slot(ctx, p);
        } else if self.payments[p as usize].slot_held {
            ctx.schedule_in(wait_ns, Event::SagaSlotFree { payment: p, n });
        }
        if n < self.max_pay_attempts(caller) {
            let d = wait_ns + self.pay_backoff(caller, n);
            ctx.schedule_in(d.max(MS), Event::PayRetry { payment: p, n });
        } else if wait_ns == 0 {
            self.finish(ctx, p, last);
        } else {
            ctx.schedule_in(wait_ns, Event::PayRetry { payment: p, n });
        }
    }

    /// Payment `p` ends for its caller with `result`. The follow-ups belong to the payment:
    /// a pending one is polled at `first_after_ms`, then every `interval_ms`; an authorized
    /// one is captured `after_ms` later.
    fn finish(&mut self, ctx: &mut Ctx<Event>, p: u32, result: PayResult) {
        self.release_slot(ctx, p);
        let pm = &self.payments[p as usize];
        let (caller, order) = (pm.caller, pm.order);
        let cfg = &self.topo.payments[pm.pay].1;
        match (result, &cfg.pending, &cfg.capture) {
            (PayResult::Pending, PendingMode::On { status_check, .. }, _)
                if status_check.max_checks > 0 =>
            {
                let first = u64::from(status_check.first_after_ms) * MS;
                ctx.schedule_in(first, Event::StatusCheck { payment: p, n: 1 });
            }
            // shortcut: timed from the authorization, not from the confirm's commit as Go's
            // checkout does; the gap is one confirm txn
            (PayResult::Authorized, _, Capture::Delayed { after_ms, .. }) => {
                ctx.schedule_in(u64::from(*after_ms) * MS, Event::Capture { payment: p });
            }
            _ => {}
        }
        self.effects.push_back(Effect::PayResult {
            caller,
            order,
            result,
        });
    }

    /// The checkout's side of D15: captured or authorized confirms; pending answers the buyer
    /// `pending` and leaves the order to its webhook or status checks; no reply is P2a's
    /// timeout; a decline or exhausted errors restore.
    pub(crate) fn pay_result(&mut self, ctx: &mut Ctx<Event>, a: u32, result: PayResult) {
        match result {
            PayResult::Captured | PayResult::Authorized => {
                self.settle_order(ctx, a, TxnKind::Confirm)
            }
            PayResult::Pending => self.respond(ctx, a, Outcome::Pending),
            PayResult::Unknown => self.payment_timeout(ctx, a),
            PayResult::Declined | PayResult::Failed => self.settle_order(ctx, a, TxnKind::Restore),
        }
    }

    /// The checkout gave up waiting for a payment reply (P2a D4): counted, logged, restored.
    fn payment_timeout(&mut self, ctx: &mut Ctx<Event>, a: u32) {
        let pay = self.payments[self.payment_of(a) as usize].pay;
        self.pay.timed_out += 1;
        self.pay_count(ctx, pay, metrics::PAY_TIMEOUT);
        let (now, buyer) = (ctx.now().as_ns(), self.attempts[a as usize].buyer);
        let co = self.topo.checkouts[self.locate(a).0].box_ix as u16;
        let kind = EvKind::Abort(AbortReason::PaymentTimeout);
        self.truth.emit(now, co, buyer, a, kind);
        if self.topo.expiry.is_some() {
            self.respond(ctx, a, Outcome::Pending);
        } else {
            self.settle_order(ctx, a, TxnKind::Restore);
        }
    }

    /// The checkout settles its order with `phase`, unless a webhook or status check already
    /// took it: then it answers at once, as a status-guarded update that changed nothing would.
    fn settle_order(&mut self, ctx: &mut Ctx<Event>, a: u32, phase: TxnKind) {
        let o = &self.orders[self.attempts[a as usize].order as usize];
        if o.status == OrderStatus::Pending && o.settling.is_none() {
            self.compensate(ctx, a, phase);
        } else if phase == TxnKind::Confirm {
            self.respond(ctx, a, Outcome::Ok);
        } else {
            self.respond(ctx, a, Outcome::PaymentFailed);
        }
    }

    /// The provider finishes payment `p`'s in-flight entry (D14) and applies the new status.
    fn complete(&mut self, ctx: &mut Ctx<Event>, p: u32) -> Completion {
        let pm = &self.payments[p as usize];
        let (order, pay, draws) = (pm.order, pm.pay, pm.draws);
        let probs = probs(&self.topo.payments[pay].1);
        let provider = &mut self.pay_boxes[pay].provider;
        if provider.status(order).is_some() {
            return Completion::NoResponse; // already finished: nothing changes
        }
        let c = provider.complete(order, draws, probs);
        let Some(status) = provider.status(order) else {
            return c;
        };
        if c == Completion::NoResponse {
            self.pay.unknown += 1;
            self.pay_count(ctx, pay, metrics::UNKNOWN);
        }
        self.changed(ctx, p, status);
        c
    }

    /// The side effects of a payment's new status, as fakepay.go's `changed` (D15). Every draw
    /// is from the payment box's stream, and only with its feature on.
    fn changed(&mut self, ctx: &mut Ctx<Event>, p: u32, status: PayStatus) {
        let (order, pay) = (
            self.payments[p as usize].order,
            self.payments[p as usize].pay,
        );
        let (cfg, s) = (&self.topo.payments[pay].1, &mut self.pay_boxes[pay].stream);
        match status {
            PayStatus::Captured => {
                self.capture(ctx, order);
                self.emit_webhook(ctx, p, PaymentEvent::Captured);
                if self.topo.expiry.is_some() {
                    let o = &self.orders[order as usize];
                    if o.status == OrderStatus::Cancelled || o.settling == Some(TxnKind::Restore) {
                        self.pay.expired_refunds += 1;
                        self.refund(ctx, order);
                    }
                }
            }
            PayStatus::Declined => {
                if let Webhooks::On {
                    late_auth_prob,
                    late_auth_delay,
                    ..
                } = &cfg.webhooks
                    && unit_f64(s) < *late_auth_prob
                {
                    ctx.schedule_in(late_auth_delay.sample_ns(s), Event::Settle { payment: p });
                }
                self.pay.failed += 1;
                self.pay_count(ctx, pay, metrics::FAILED);
                self.pay_event(ctx, order, EvKind::PaymentFailed);
                self.emit_webhook(ctx, p, PaymentEvent::Declined);
            }
            PayStatus::Pending => {
                if let PendingMode::On {
                    settle,
                    settle_fail_prob,
                    ..
                } = &cfg.pending
                {
                    ctx.schedule_in(settle.sample_ns(s), Event::Settle { payment: p });
                    self.payments[p as usize].settle_fail = unit_f64(s) < *settle_fail_prob;
                }
                self.pay.pending += 1;
                self.pay_count(ctx, pay, metrics::PENDING);
                self.pay_event(ctx, order, EvKind::PaymentPending);
            }
            PayStatus::Authorized => {
                if let Capture::Delayed { auto_void_ms, .. } = cfg.capture {
                    let d = u64::from(auto_void_ms) * MS;
                    ctx.schedule_in(d, Event::AutoVoid { payment: p });
                }
            }
            PayStatus::Failed => {
                self.pay.errors += 1;
                self.pay_count(ctx, pay, metrics::PAY_ERROR);
            }
            PayStatus::Refunded => self.emit_webhook(ctx, p, PaymentEvent::Refunded),
            PayStatus::Voided => {} // no money moved: no event
        }
    }

    /// D15: `payment.<event>` to the caller box after a `delay` sample, and with
    /// `duplicate_prob` a second copy with its own delay, so copies may arrive out of order.
    fn emit_webhook(&mut self, ctx: &mut Ctx<Event>, p: u32, event: PaymentEvent) {
        let pay = self.payments[p as usize].pay;
        let (cfg, s) = (&self.topo.payments[pay].1, &mut self.pay_boxes[pay].stream);
        let Webhooks::On {
            delay,
            duplicate_prob,
            ..
        } = &cfg.webhooks
        else {
            return;
        };
        let copy = EVENTS.iter().position(|&e| e == event).unwrap_or(0) as u32 * 2;
        ctx.schedule_in(delay.sample_ns(s), Event::Webhook { payment: p, copy });
        if unit_f64(s) < *duplicate_prob {
            let copy = copy + 1;
            ctx.schedule_in(delay.sample_ns(s), Event::Webhook { payment: p, copy });
        }
    }

    /// A webhook copy reaches the caller box (D15): counted at the provider, then handled on a
    /// checkout thread or worker slot (`payment.refunded` needs no handling).
    pub(crate) fn webhook(&mut self, ctx: &mut Ctx<Event>, p: u32, copy: u32) {
        let event = EVENTS[(copy / 2) as usize];
        let pm = &self.payments[p as usize];
        let (order, pay, caller, worker) = (pm.order, pm.pay, pm.caller, pm.worker);
        self.pay.webhooks += 1;
        ctx.metrics.inc(self.hd().webhooks[pay], 1);
        let caller_box = match caller {
            Caller::Attempt(a) => self.topo.checkouts[self.locate(a).0].box_ix as u16,
            Caller::Job(_) => {
                let w = usize::from(worker.expect("job payment records worker"));
                self.topo.workers[w].box_ix as u16
            }
            Caller::System(_) => return,
        };
        let o = &self.orders[order as usize];
        let (now, buyer, created_by) = (ctx.now().as_ns(), o.buyer, o.created_ev.attempt);
        self.truth
            .emit(now, caller_box, buyer, created_by, EvKind::Webhook(event));
        if event != PaymentEvent::Refunded {
            let declined = event == PaymentEvent::Declined;
            match caller {
                Caller::Attempt(a) => self.system_attempt(ctx, a, order, declined),
                Caller::Job(_) => {
                    let w = usize::from(worker.expect("job payment records worker"));
                    self.worker_system_attempt(ctx, w, order, declined);
                }
                Caller::System(_) => {}
            }
        }
    }

    /// D15 status check `n` of pending payment `p`: a final status settles the order through a
    /// system attempt or worker job; still pending polls again, at most `max_checks` times. An
    /// order already settled (or being settled) stops the polling.
    pub(crate) fn status_check(&mut self, ctx: &mut Ctx<Event>, p: u32, n: u32) {
        let pm = &self.payments[p as usize];
        let (order, pay, caller, worker) = (pm.order, pm.pay, pm.caller, pm.worker);
        let o = &self.orders[order as usize];
        if o.status != OrderStatus::Pending || o.settling.is_some() {
            return;
        }
        let settle = |this: &mut Self, ctx: &mut Ctx<Event>, declined: bool| match caller {
            Caller::Attempt(a) => this.system_attempt(ctx, a, order, declined),
            Caller::Job(_) => {
                let w = usize::from(worker.expect("job payment records worker"));
                this.worker_system_attempt(ctx, w, order, declined);
            }
            Caller::System(_) => {}
        };
        match self.pay_boxes[pay].provider.status(order) {
            Some(PayStatus::Captured) => settle(self, ctx, false),
            Some(PayStatus::Declined) => settle(self, ctx, true),
            _ => {
                if let PendingMode::On { status_check, .. } = &self.topo.payments[pay].1.pending
                    && n < status_check.max_checks
                {
                    let d = u64::from(status_check.interval_ms) * MS;
                    ctx.schedule_in(
                        d,
                        Event::StatusCheck {
                            payment: p,
                            n: n + 1,
                        },
                    );
                }
            }
        }
    }

    /// D15: the provider moves payment `p` on its own. A pending one settles (declined with
    /// `settle_fail_prob`, else captured, or authorized under delayed capture); a declined one
    /// late-authorizes to captured.
    pub(crate) fn settle(&mut self, ctx: &mut Ctx<Event>, p: u32) {
        let pm = &self.payments[p as usize];
        let (order, pay, fail) = (pm.order, pm.pay, pm.settle_fail);
        let manual = matches!(self.topo.payments[pay].1.capture, Capture::Delayed { .. });
        let provider = &mut self.pay_boxes[pay].provider;
        let Some(from) = provider.status(order) else {
            return;
        };
        let to = match from {
            PayStatus::Pending if fail => PayStatus::Declined,
            PayStatus::Pending if manual => PayStatus::Authorized,
            PayStatus::Pending | PayStatus::Declined => PayStatus::Captured,
            _ => return,
        };
        provider.transition(order, from, to);
        self.changed(ctx, p, to);
    }

    /// D15 delayed capture: the caller captures the authorization. One that auto-voided first
    /// stays voided, and the order keeps no money (the lesson the checks show).
    pub(crate) fn capture_call(&mut self, ctx: &mut Ctx<Event>, p: u32) {
        let pm = &self.payments[p as usize];
        if self.pay_boxes[pm.pay].provider.capture(pm.order) {
            self.changed(ctx, p, PayStatus::Captured);
        }
    }

    /// D15: an authorization never captured voids itself; no money moved, so no event.
    pub(crate) fn auto_void(&mut self, p: u32) {
        let pm = &self.payments[p as usize];
        self.pay_boxes[pm.pay].provider.void(pm.order);
    }

    /// D15: refunds `order`'s capture, which settles a capture on a cancelled or expired order.
    /// Anything but a captured payment is left as is.
    // shortcut: a refund is instant; give it a latency sample if refund timing matters
    pub(crate) fn refund(&mut self, ctx: &mut Ctx<Event>, order: u32) {
        let p = self.orders[order as usize].payment;
        if p == NONE {
            return;
        }
        let pay = self.payments[p as usize].pay;
        if !self.pay_boxes[pay].provider.refund(order) {
            return;
        }
        self.orders[order as usize].refunds += 1;
        self.pay.refunded += 1;
        self.pay_count(ctx, pay, metrics::REFUNDED);
        self.pay_event(ctx, order, EvKind::PaymentRefunded);
        self.changed(ctx, p, PayStatus::Refunded);
    }

    /// Records a capture on the order; the first one is the checks' evidence.
    fn capture(&mut self, ctx: &mut Ctx<Event>, order: u32) {
        let ev = self.pay_event(ctx, order, EvKind::PaymentCaptured);
        let o = &mut self.orders[order as usize];
        o.capture_ev.get_or_insert(ev);
        o.captures += 1;
        let pay = self.payments[o.payment as usize].pay;
        self.pay.captured += 1;
        self.pay_count(ctx, pay, metrics::CAPTURED);
    }

    /// A domain event on `order`'s payment box, for its buyer and the attempt that created it.
    fn pay_event(&mut self, ctx: &Ctx<Event>, order: u32, kind: EvKind) -> Ev {
        let o = &self.orders[order as usize];
        let pay = self.payments[o.payment as usize].pay;
        let pay_box = self.topo.payments[pay].0 as u16;
        let (buyer, a) = (o.buyer, o.created_ev.attempt);
        self.truth.emit(ctx.now().as_ns(), pay_box, buyer, a, kind)
    }

    pub(crate) fn pay_count(&self, ctx: &mut Ctx<Event>, pay: usize, outcome: usize) {
        ctx.metrics.inc(self.hd().payments[pay][outcome], 1);
    }

    /// The payment of the order attempt `a` committed.
    fn payment_of(&self, a: u32) -> u32 {
        self.orders[self.attempts[a as usize].order as usize].payment
    }

    /// The request every call of payment `p` sends: equal across calls, so a retry replays.
    fn pay_req(&self, p: u32) -> PayReq {
        let order = self.payments[p as usize].order;
        PayReq {
            order: u64::from(order),
            buyer: self.orders[order as usize].buyer,
            amount: 100, // one unit, in cents
        }
    }

    /// P2a D4: the caller stops waiting at `timeout_ms`, or at the payment window if shorter.
    fn deadline_ns(&self, pay: usize) -> u64 {
        let timeout_ms = self.topo.payments[pay].1.timeout_ms;
        u64::from(timeout_ms.min(self.scenario.payment_window_ms)) * MS
    }

    /// `payment_retry.max_attempts` of `caller`.
    fn max_pay_attempts(&self, caller: Caller) -> u32 {
        match caller {
            Caller::Attempt(a) => {
                let c = self.locate(a).0;
                self.topo.checkouts[c].payment_retry.max_attempts
            }
            Caller::Job(j) => {
                let w = usize::from(self.jobs.get(j).worker);
                self.topo.workers[w].cfg.payment_retry.max_attempts
            }
            Caller::System(_) => 1,
        }
    }

    /// `caller`'s backoff before its `n`-th payment retry.
    fn pay_backoff(&mut self, caller: Caller, n: u32) -> u64 {
        match caller {
            Caller::Attempt(a) => self.pay_backoff_ns(self.locate(a).0, a, n),
            Caller::Job(j) => {
                let w = usize::from(self.jobs.get(j).worker);
                let b = &self.topo.workers[w].cfg.payment_retry.backoff;
                crate::model::backoff_ns(b, n, 0, &mut self.workers[w].retry)
            }
            Caller::System(_) => 0,
        }
    }
}
