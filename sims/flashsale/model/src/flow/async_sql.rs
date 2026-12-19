//! SQL statement timing for background jobs.

use std::collections::{BTreeMap, VecDeque};

use failcraft_schema::{Backoff, FaultKind, Role};

use super::faults::{Effect, Timeline};
use super::payment::{AuthorizationKey, WorkerDelivery};
use super::server::{backoff_mean_s, service};
use crate::entities::TxnKind;
use crate::sql::programs::{Step, program_of};
use crate::validate::Topology;

pub(super) fn has_fault(topo: &Topology, store: usize) -> bool {
    topo.faults.iter().any(|fault| {
        matches!(fault.fault.target, Role::StockStore | Role::OrderStore)
            && !matches!(fault.kind, FaultKind::Failover {})
            && fault.stores.contains(&store)
    })
}

fn ticks(s: f64, dt_s: f64) -> usize {
    ((s / dt_s).ceil() as usize).max(1)
}

#[derive(Clone, Copy)]
pub(super) struct Timing {
    pub(super) box_ix: usize,
    dt_s: f64,
    statement_s: f64,
    commit_s: f64,
    pub(super) statements: usize,
}

impl Timing {
    pub(super) fn for_program(topo: &Topology, store: usize, dt_s: f64, program: &[Step]) -> Self {
        let statements = program
            .iter()
            .filter(|step| !matches!(step, Step::App | Step::Commit))
            .count();
        Self::new(topo, store, dt_s, statements)
    }

    pub(super) fn new(topo: &Topology, store: usize, dt_s: f64, statements: usize) -> Self {
        let s = &topo.stores[store];
        let (statement, commit) = crate::sql::times(&s.cfg);
        Self {
            box_ix: s.box_ix,
            dt_s,
            statement_s: service(statement).mean_s,
            commit_s: service(commit).mean_s,
            statements,
        }
    }

    fn statement_end(self, k: usize, remaining: usize, effect: Effect) -> usize {
        let service = if remaining > 0 {
            self.statement_s
        } else {
            self.commit_s
        };
        k.saturating_add(ticks(service + effect.delay_ns as f64 / 1e9, self.dt_s))
    }

    pub(super) fn start(self, k: usize, effect: Effect) -> Transaction {
        Transaction {
            due: self.statement_end(k, self.statements, effect),
            remaining: self.statements,
            generation: effect.disruption,
        }
    }
}

pub(super) struct Transaction {
    pub(super) due: usize,
    remaining: usize,
    generation: usize,
}

pub(super) enum Status {
    Active,
    Committed,
    Interrupted,
}

impl Transaction {
    pub(super) fn advance(&mut self, k: usize, timing: Timing, effect: Effect) -> Status {
        if effect.disruption != self.generation {
            return Status::Interrupted;
        }
        if k < self.due {
            return Status::Active;
        }
        if effect.pause_ns > 0 {
            self.due = k.saturating_add(ticks(effect.pause_ns as f64 / 1e9, timing.dt_s));
        } else if self.remaining > 0 {
            self.remaining -= 1;
            self.due = timing.statement_end(k, self.remaining, effect);
        } else {
            return Status::Committed;
        }
        Status::Active
    }
}

pub(super) fn supports_expiry(topo: &Topology) -> bool {
    let checkout_payments = topo.checkouts.iter().filter(|c| c.payment.is_some());
    let worker_payments = topo.workers.iter().filter(|w| w.payment.is_some());
    checkout_payments.count() + worker_payments.count() == 1
}

pub(super) struct ExpirySql {
    timing: Timing,
    effect: Effect,
    transaction: Option<Transaction>,
    selected: f64,
}

pub(super) enum ExpiryStep {
    Idle,
    Selected,
    Committed,
    Interrupted,
}

impl ExpirySql {
    pub(super) fn new(topo: &Topology, dt_s: f64) -> Option<Self> {
        let expiry = topo.expiry.as_ref()?;
        let store = expiry.order_store;
        let restarting_worker = (0..topo.workers.len()).any(|index| {
            super::queue::has_worker_restart(topo, index)
                && super::queue::supports_paid_restart(topo, index)
        });
        if !(has_fault(topo, store) || super::queue::reconciles_expiry(topo) || restarting_worker)
            || !supports_expiry(topo)
        {
            return None;
        }
        let program = crate::sql::programs::expire(&topo.stores[store].cfg);
        Some(Self {
            timing: Timing::for_program(topo, store, dt_s, program),
            effect: Effect::default(),
            transaction: None,
            selected: 0.0,
        })
    }

    pub(super) fn apply_fault(&mut self, faults: &Timeline) {
        self.effect = faults.effect(self.timing.box_ix);
    }

    pub(super) fn step(&mut self, k: usize, scheduled: bool, available: f64) -> f64 {
        match self.advance(k, scheduled) {
            ExpiryStep::Selected => self.selected = available,
            ExpiryStep::Committed => return std::mem::take(&mut self.selected).min(available),
            ExpiryStep::Interrupted => self.selected = 0.0,
            ExpiryStep::Idle => {}
        }
        0.0
    }

    pub(super) fn advance(&mut self, k: usize, scheduled: bool) -> ExpiryStep {
        let mut result = ExpiryStep::Idle;
        if let Some(txn) = &mut self.transaction {
            let before_first_statement = txn.remaining == self.timing.statements;
            match txn.advance(k, self.timing, self.effect) {
                Status::Active => {
                    if before_first_statement && txn.remaining < self.timing.statements {
                        return ExpiryStep::Selected;
                    }
                    return ExpiryStep::Idle;
                }
                Status::Committed => {
                    self.transaction = None;
                    return ExpiryStep::Committed;
                }
                Status::Interrupted => {
                    self.transaction = None;
                    result = ExpiryStep::Interrupted;
                }
            }
        }
        if scheduled {
            self.transaction = Some(self.timing.start(k, self.effect));
        }
        result
    }

    pub(super) fn state_bits(&self, push: &mut impl FnMut(f64)) {
        push(self.selected);
        push(self.transaction.as_ref().map_or(0.0, |txn| txn.due as f64));
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct Settled {
    pub(super) confirmed: f64,
    pub(super) early: f64,
    pub(super) restored: f64,
    pub(super) captured_restore: f64,
    pub(super) system_confirmed: f64,
    pub(super) system_restored: f64,
    pub(super) authorized: f64,
}

impl Settled {
    pub(super) fn total(self) -> f64 {
        self.confirmed + self.restored
    }

    pub(super) fn broker_total(self) -> f64 {
        (self.total() - self.system_confirmed - self.system_restored).max(0.0)
    }

    pub(super) fn scaled(self, share: f64) -> Self {
        Self {
            confirmed: self.confirmed * share,
            early: self.early * share,
            restored: self.restored * share,
            captured_restore: self.captured_restore * share,
            system_confirmed: self.system_confirmed * share,
            system_restored: self.system_restored * share,
            authorized: self.authorized * share,
        }
    }
}

#[derive(Default)]
pub(super) struct SettlementResult {
    pub(super) orders: Settled,
    pub(super) statements: f64,
    pub(super) interrupted: f64,
    pub(super) timed_out: f64,
    pub(super) payments: Vec<PaymentSettlement>,
}

#[derive(Clone, Copy)]
pub(super) enum PaymentSettlementKey {
    Authorization(AuthorizationKey),
    Restore(WorkerDelivery),
}

#[derive(Clone, Copy)]
pub(super) struct PaymentSettlement {
    pub(super) key: PaymentSettlementKey,
    pub(super) orders: Settled,
}

impl PaymentSettlement {
    pub(super) fn created(self) -> usize {
        match self.key {
            PaymentSettlementKey::Authorization(key) => key.created(),
            PaymentSettlementKey::Restore((_, created)) => created,
        }
    }
}

#[derive(Clone, Copy)]
struct Job {
    orders: Settled,
    payment: Option<PaymentSettlementKey>,
    queued: usize,
    tries: usize,
}

impl Job {
    fn timing(self, confirm: Timing, restore: Timing) -> Timing {
        if self.orders.confirmed > 0.0 {
            confirm
        } else {
            restore
        }
    }
}

pub(super) struct SettlementSql {
    confirm: Timing,
    restore: Timing,
    slots: f64,
    timeout: usize,
    backoff: Backoff,
    waiting: VecDeque<Job>,
    active: Vec<(Job, Transaction)>,
    retries: BTreeMap<usize, Vec<Job>>,
}

impl SettlementSql {
    pub(super) fn new(topo: &Topology, index: usize, dt_s: f64) -> Option<Self> {
        let w = &topo.workers[index];
        let restore = w.stock_store.unwrap_or(w.db);
        if w.payment.is_none()
            || !super::worker_sql::supports_worker(topo, index)
            || !(has_fault(topo, w.db)
                || has_fault(topo, restore)
                || (super::queue::has_worker_restart(topo, index)
                    && super::queue::supports_paid_restart(topo, index)))
        {
            return None;
        }
        let restore_program = program_of(&topo.stores[restore].cfg, TxnKind::Restore);
        Some(Self {
            confirm: Timing::new(topo, w.db, dt_s, 1),
            restore: Timing::for_program(topo, restore, dt_s, restore_program),
            slots: f64::from(w.cfg.replicas * w.cfg.pool_size),
            timeout: ticks(f64::from(w.cfg.db_timeout_ms) / 1e3, dt_s),
            backoff: w.cfg.retry.backoff.clone(),
            waiting: VecDeque::new(),
            active: Vec::new(),
            retries: BTreeMap::new(),
        })
    }

    pub(super) fn pool_busy(&self) -> f64 {
        self.active.iter().map(|(job, _)| job.orders.total()).sum()
    }

    pub(super) fn in_flight(&self) -> f64 {
        self.pool_busy()
            + self
                .waiting
                .iter()
                .chain(self.retries.values().flatten())
                .map(|job| job.orders.total())
                .sum::<f64>()
    }

    pub(super) fn interrupt_worker(&mut self) -> Settled {
        let mut interrupted = Settled::default();
        for job in self
            .waiting
            .drain(..)
            .chain(self.active.drain(..).map(|(job, _)| job))
            .chain(std::mem::take(&mut self.retries).into_values().flatten())
        {
            interrupted.confirmed += job.orders.confirmed;
            interrupted.restored += job.orders.restored;
            interrupted.captured_restore += job.orders.captured_restore;
            interrupted.system_confirmed += job.orders.system_confirmed;
            interrupted.system_restored += job.orders.system_restored;
            interrupted.authorized += job.orders.authorized;
        }
        interrupted
    }

    fn retry(&mut self, k: usize, mut job: Job) {
        job.tries += 1;
        let backoff = backoff_mean_s(&self.backoff, job.tries).max(0.001);
        job.queued = k.saturating_add(ticks(backoff, self.confirm.dt_s));
        self.retries.entry(job.queued).or_default().push(job);
    }

    pub(super) fn step(
        &mut self,
        k: usize,
        mut due: Settled,
        payments: Vec<PaymentSettlement>,
        purchase_busy: f64,
        faults: &Timeline,
    ) -> SettlementResult {
        let mut result = SettlementResult::default();
        let mut active = std::mem::take(&mut self.active);
        active.retain_mut(|(job, txn)| {
            let timing = job.timing(self.confirm, self.restore);
            match txn.advance(k, timing, faults.effect(timing.box_ix)) {
                Status::Active => true,
                Status::Committed => {
                    result.orders.confirmed += job.orders.confirmed;
                    result.orders.early += job.orders.early;
                    result.orders.restored += job.orders.restored;
                    result.orders.captured_restore += job.orders.captured_restore;
                    result.orders.system_confirmed += job.orders.system_confirmed;
                    result.orders.system_restored += job.orders.system_restored;
                    result.orders.authorized += job.orders.authorized;
                    if let Some(key) = job.payment {
                        result.payments.push(PaymentSettlement {
                            key,
                            orders: job.orders,
                        });
                    }
                    result.statements += job.orders.total() * timing.statements as f64;
                    false
                }
                Status::Interrupted => {
                    result.interrupted += job.orders.total();
                    self.retry(k, *job);
                    false
                }
            }
        });
        self.active = active;
        self.waiting
            .extend(self.retries.remove(&k).unwrap_or_default());
        for payment in &payments {
            due.restored -= payment.orders.restored;
            due.system_restored -= payment.orders.system_restored;
            due.captured_restore -= payment.orders.captured_restore;
        }
        due.restored = due.restored.max(0.0);
        due.system_restored = due.system_restored.max(0.0);
        due.captured_restore = due.captured_restore.max(0.0);
        for orders in [
            Settled {
                restored: 0.0,
                captured_restore: 0.0,
                system_restored: 0.0,
                ..due
            },
            Settled {
                restored: due.restored,
                captured_restore: due.captured_restore,
                system_restored: due.system_restored,
                ..Settled::default()
            },
        ] {
            if orders.total() > 0.0 {
                self.waiting.push_back(Job {
                    orders,
                    payment: None,
                    queued: k,
                    tries: 0,
                });
            }
        }
        self.waiting.extend(payments.into_iter().map(|payment| Job {
            orders: payment.orders,
            payment: Some(payment.key),
            queued: k,
            tries: 0,
        }));
        while self
            .waiting
            .front()
            .is_some_and(|job| k - job.queued >= self.timeout)
        {
            let job = self.waiting.pop_front().expect("checked queue front");
            result.timed_out += job.orders.total();
            self.retry(k, job);
        }
        let mut free = self.slots - self.pool_busy() - purchase_busy;
        while free > 1e-12 {
            let Some(mut job) = self.waiting.pop_front() else {
                break;
            };
            if job.orders.total() > free {
                let share = free / job.orders.total();
                self.waiting.push_front(Job {
                    orders: job.orders.scaled(1.0 - share),
                    ..job
                });
                job.orders = job.orders.scaled(share);
            }
            free -= job.orders.total();
            let timing = job.timing(self.confirm, self.restore);
            self.active
                .push((job, timing.start(k, faults.effect(timing.box_ix))));
        }
        result
    }
}
