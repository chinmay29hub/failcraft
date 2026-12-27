//! Pending payment cohorts shared by expiry and reconciliation.

use std::collections::BTreeMap;

use super::async_sql::Settled;

#[derive(Default)]
struct Cohort {
    expires: usize,
    pending: f64,
    unpaid: f64,
    captured: f64,
    declined: f64,
    expiring: f64,
    future_capture: f64,
    rate_retries: f64,
    awaiting_refund: f64,
}

#[derive(Default)]
pub(super) struct PendingExpiry {
    orders: BTreeMap<usize, Cohort>,
    outcomes: BTreeMap<(usize, usize), Settled>, // provider completion, payment start
    expired_unpaid: BTreeMap<usize, f64>,
}

impl PendingExpiry {
    pub(super) fn reserve(&mut self, started: usize, expires: usize, mass: f64) {
        let cohort = self.orders.entry(started).or_default();
        cohort.expires = expires;
        cohort.pending += mass;
    }

    pub(super) fn reserve_unpaid(&mut self, created: usize, expires: usize, mass: f64) {
        self.reserve(created, expires, mass);
        self.orders
            .get_mut(&created)
            .expect("reserved cohort")
            .unpaid += mass;
    }

    pub(super) fn begin_payment(&mut self, created: usize, mass: f64) {
        if let Some(cohort) = self.orders.get_mut(&created) {
            cohort.unpaid = (cohort.unpaid - mass).max(0.0);
        }
    }

    pub(super) fn expect_capture(&mut self, created: usize, mass: f64) {
        if let Some(cohort) = self.orders.get_mut(&created) {
            cohort.future_capture += mass;
        }
    }

    pub(super) fn expect_rate_retry(&mut self, created: usize, mass: f64) {
        if let Some(cohort) = self.orders.get_mut(&created) {
            cohort.rate_retries += mass;
        }
    }

    pub(super) fn dispatched_rate_retry(&mut self, created: usize, mass: f64) {
        if let Some(cohort) = self.orders.get_mut(&created) {
            cohort.rate_retries = (cohort.rate_retries - mass).max(0.0);
            cohort.awaiting_refund = cohort
                .awaiting_refund
                .min(cohort.future_capture + cohort.rate_retries);
            if cohort.finished() {
                self.orders.remove(&created);
            }
        }
    }

    pub(super) fn claim_rate_retry(&mut self, created: usize, waiting: f64) -> f64 {
        let Some(cohort) = self.orders.get_mut(&created) else {
            return 0.0;
        };
        let restored = waiting
            .min((cohort.pending - cohort.unpaid - cohort.captured - cohort.declined).max(0.0));
        cohort.pending -= restored;
        cohort.expiring = (cohort.expiring - restored).max(0.0);
        cohort.awaiting_refund += restored;
        restored
    }

    pub(super) fn claim_unpaid(&mut self, created: usize, mass: f64) -> f64 {
        let Some(cohort) = self.orders.get_mut(&created) else {
            return 0.0;
        };
        let claimed = cohort.unpaid.min(mass);
        cohort.unpaid -= claimed;
        cohort.pending -= claimed;
        cohort.expiring = (cohort.expiring - claimed).max(0.0);
        claimed
    }

    pub(super) fn claim_authorized(&mut self, created: usize, mass: f64) -> f64 {
        let Some(cohort) = self.orders.get_mut(&created) else {
            return 0.0;
        };
        let claimed =
            mass.min((cohort.pending - cohort.captured - cohort.unpaid - cohort.declined).max(0.0));
        cohort.pending -= claimed;
        cohort.expiring = (cohort.expiring - claimed).max(0.0);
        claimed
    }

    pub(super) fn complete_authorized_capture(
        &mut self,
        created: usize,
        open: f64,
        settling: f64,
    ) -> (f64, f64) {
        if let Some(cohort) = self.orders.get_mut(&created) {
            cohort.future_capture = (cohort.future_capture - settling).max(0.0);
        }
        self.complete_payment(
            created,
            Settled {
                confirmed: open,
                ..Settled::default()
            },
        )
    }

    pub(super) fn take_expired_unpaid(&mut self) -> BTreeMap<usize, f64> {
        std::mem::take(&mut self.expired_unpaid)
    }

    /// A live worker can settle only the share that is still pending.
    pub(super) fn settle_followup(
        &mut self,
        created: usize,
        orders: Settled,
        late_decline: f64,
    ) -> (Settled, f64) {
        let Some(cohort) = self.orders.get_mut(&created) else {
            return (Settled::default(), 0.0);
        };
        let captured = cohort.captured.min(orders.confirmed);
        let restored = orders
            .restored
            .min((cohort.pending - cohort.captured - cohort.unpaid).max(0.0));
        let captured_restore = (orders.restored - restored)
            .min(late_decline)
            .min((cohort.captured - captured).max(0.0));
        cohort.expect_refund(restored);
        cohort.pending -= captured + restored + captured_restore;
        cohort.captured -= captured + captured_restore;
        cohort.declined = (cohort.declined - restored).max(0.0);
        cohort.expiring = (cohort.expiring - captured - restored - captured_restore).max(0.0);
        (
            Settled {
                confirmed: captured,
                early: orders.early.min(captured),
                restored: restored + captured_restore,
                ..Settled::default()
            },
            captured_restore,
        )
    }

    pub(super) fn complete_late_authorization(
        &mut self,
        created: usize,
        captured: f64,
    ) -> (f64, f64) {
        if let Some(cohort) = self.orders.get_mut(&created) {
            cohort.declined = (cohort.declined - captured).max(0.0);
        }
        self.complete_payment(
            created,
            Settled {
                confirmed: captured,
                ..Settled::default()
            },
        )
    }

    pub(super) fn complete_payment(&mut self, created: usize, outcomes: Settled) -> (f64, f64) {
        let Some(cohort) = self.orders.get_mut(&created) else {
            return (0.0, 0.0);
        };
        let refund = cohort.awaiting_refund.min(outcomes.confirmed);
        let captured = (outcomes.confirmed - refund)
            .min((cohort.pending - cohort.captured - cohort.unpaid).max(0.0));
        cohort.captured += captured;
        cohort.declined = (cohort.declined + outcomes.restored)
            .min((cohort.pending - cohort.captured - cohort.unpaid).max(0.0));
        cohort.awaiting_refund -= refund;
        cohort.future_capture = (cohort.future_capture - outcomes.confirmed).max(0.0);
        if cohort.finished() {
            self.orders.remove(&created);
        }
        (captured, refund)
    }

    pub(super) fn schedule_capture(&mut self, started: usize, due: usize, mass: f64) {
        if let Some(cohort) = self.orders.get_mut(&started) {
            cohort.future_capture += mass;
            self.outcomes.entry((due, started)).or_default().confirmed += mass;
        }
    }

    pub(super) fn schedule_failure(&mut self, started: usize, due: usize, mass: f64) {
        self.outcomes.entry((due, started)).or_default().restored += mass;
    }

    /// Apply provider outcomes before selecting expiry or reconciliation work.
    pub(super) fn receive(&mut self, k: usize) -> (f64, f64) {
        let (mut pending, mut refunded) = (0.0, 0.0);
        while self
            .outcomes
            .first_key_value()
            .is_some_and(|(&(due, _), _)| due <= k)
        {
            let ((_, started), outcomes) = self.outcomes.pop_first().expect("checked due outcome");
            let (captured, refund) = self.complete_payment(started, outcomes);
            pending += captured;
            refunded += refund;
        }
        (pending, refunded)
    }

    pub(super) fn select_expiry(&mut self, k: usize, mut batch: f64) {
        for cohort in self
            .orders
            .values_mut()
            .take_while(|cohort| cohort.expires <= k)
        {
            cohort.expiring = batch.min(cohort.pending);
            batch -= cohort.expiring;
        }
    }

    pub(super) fn interrupt_expiry(&mut self) {
        for cohort in self.orders.values_mut() {
            cohort.expiring = 0.0;
        }
    }

    pub(super) fn commit_expiry(&mut self, k: usize) -> (f64, f64) {
        let mut released = 0.0;
        let mut refunded = 0.0;
        for (&created, cohort) in self
            .orders
            .iter_mut()
            .take_while(|(_, cohort)| cohort.expires <= k)
        {
            let expired = std::mem::take(&mut cohort.expiring);
            let captured = expired.min(cohort.captured);
            let declined = (expired - captured).min(cohort.declined);
            let unpaid = (expired - captured - declined).min(cohort.unpaid);
            cohort.expect_refund((expired - captured - unpaid).max(0.0));
            cohort.pending -= expired;
            cohort.captured -= captured;
            cohort.declined -= declined;
            cohort.unpaid -= unpaid;
            if unpaid > 0.0 {
                *self.expired_unpaid.entry(created).or_default() += unpaid;
            }
            refunded += captured;
            released += expired;
        }
        self.remove_finished();
        (released, refunded)
    }

    /// Once a reconciler claims a provider outcome, expiry can no longer select it.
    pub(super) fn claim(
        &mut self,
        oldest: Option<usize>,
        selected: &mut BTreeMap<usize, Settled>,
    ) -> f64 {
        let mut protected = 0.0;
        for (&started, cohort) in &mut self.orders {
            protected += cohort.captured;
            if oldest.is_some_and(|oldest| started <= oldest) {
                let captured = std::mem::take(&mut cohort.captured);
                let declined = std::mem::take(&mut cohort.declined);
                cohort.expect_refund(declined);
                if captured + declined > 0.0 {
                    let orders = selected.entry(started).or_default();
                    orders.confirmed += captured;
                    orders.restored += declined;
                }
                cohort.pending = (cohort.pending - captured - declined).max(0.0);
                cohort.expiring = (cohort.expiring - captured - declined).max(0.0);
            }
        }
        self.remove_finished();
        protected
    }

    fn remove_finished(&mut self) {
        self.orders.retain(|_, cohort| !cohort.finished());
    }

    pub(super) fn state_bits(&self, push: &mut impl FnMut(f64)) {
        for (&started, cohort) in &self.orders {
            push(started as f64);
            push(cohort.pending);
            push(cohort.unpaid);
            push(cohort.captured);
            push(cohort.declined);
            push(cohort.expiring);
            push(cohort.future_capture);
            push(cohort.rate_retries);
            push(cohort.awaiting_refund);
        }
    }
}

impl Cohort {
    fn expect_refund(&mut self, cancelled: f64) {
        let available = (self.future_capture + self.rate_retries - self.awaiting_refund).max(0.0);
        self.awaiting_refund += cancelled.min(available);
    }

    fn finished(&self) -> bool {
        self.pending <= 1e-12 && self.future_capture <= 1e-12 && self.rate_retries <= 1e-12
    }
}
