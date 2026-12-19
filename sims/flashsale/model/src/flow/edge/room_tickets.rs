//! Waiting tickets and active seats for buyer and bot account ranges.

use std::collections::BTreeMap;

use super::limit::buyer_sends;
use crate::flow::client::{AttemptClock, BotVisit, DrawVisit, MAX_TRIES, Sends};

#[derive(Clone, Copy, Debug, Ord, PartialOrd, Eq, PartialEq)]
pub(super) enum RoomAccount {
    Buyer(usize),
    Bot(usize, u32),
}

#[derive(Clone, Copy)]
enum RoomAttempt {
    Buyer(DrawVisit),
    Bot(BotVisit),
}

#[derive(Clone, Copy)]
pub(super) struct RoomVisit {
    attempt: RoomAttempt,
    pub(super) from: f64,
    pub(super) to: f64,
    pub(super) room_until_s: f64,
}

impl From<DrawVisit> for RoomVisit {
    fn from(visit: DrawVisit) -> Self {
        Self {
            attempt: RoomAttempt::Buyer(visit),
            from: visit.from,
            to: visit.to,
            room_until_s: visit.room_until_s,
        }
    }
}

impl From<BotVisit> for RoomVisit {
    fn from(visit: BotVisit) -> Self {
        Self {
            attempt: RoomAttempt::Bot(visit),
            from: visit.from,
            to: visit.to,
            room_until_s: 0.0,
        }
    }
}

impl RoomVisit {
    pub(super) fn account(self) -> RoomAccount {
        match self.attempt {
            RoomAttempt::Buyer(visit) => RoomAccount::Buyer(visit.origin),
            RoomAttempt::Bot(visit) => RoomAccount::Bot(visit.origin, visit.account),
        }
    }

    pub(super) fn mass(self) -> f64 {
        let issued = match self.attempt {
            RoomAttempt::Buyer(visit) => visit.issued_share,
            RoomAttempt::Bot(visit) => visit.issued_share,
        };
        (self.to - self.from) * issued.unwrap_or(1.0)
    }

    fn timed_out(self) -> bool {
        match self.attempt {
            RoomAttempt::Buyer(visit) => visit.timed_out,
            RoomAttempt::Bot(visit) => visit.timed_out,
        }
    }

    pub(super) fn add_to(self, sends: &mut Sends) {
        let Self {
            from,
            to,
            room_until_s,
            ..
        } = self;
        match self.attempt {
            RoomAttempt::Buyer(visit) => sends.draw_visits.push(DrawVisit {
                from,
                to,
                room_until_s,
                ..visit
            }),
            RoomAttempt::Bot(visit) => sends.add_bot(BotVisit { from, to, ..visit }),
        }
    }

    fn slice(self, start: f64, share: f64) -> Option<Self> {
        let width = self.to - self.from;
        let from = self.from + width * start;
        let to = (self.from + width * (start + share)).min(self.to);
        (to > from).then_some(Self { from, to, ..self })
    }

    pub(super) fn take_share(waiting: &mut Vec<Self>, share: f64, ready: &mut Vec<Self>) {
        if share >= 1.0 {
            ready.append(waiting);
            return;
        }
        ready.extend(waiting.iter().filter_map(|visit| visit.slice(0.0, share)));
        waiting.retain_mut(|visit| {
            if let Some(rest) = visit.slice(share, 1.0 - share) {
                *visit = rest;
                true
            } else {
                false
            }
        });
    }
}

pub(super) fn take_visits(sends: &mut Sends) -> impl Iterator<Item = RoomVisit> + use<> {
    std::mem::take(&mut sends.draw_visits)
        .into_iter()
        .map(RoomVisit::from)
        .chain(
            std::mem::take(&mut sends.bot_visits)
                .into_iter()
                .map(RoomVisit::from),
        )
}

pub(super) fn room_sends(source: &Sends, visits: Vec<RoomVisit>) -> Sends {
    let mut parts = Sends {
        bot_edge_s: source.bot_edge_s,
        ..Sends::default()
    };
    for visit in visits {
        visit.add_to(&mut parts);
    }
    let mut result = buyer_sends(source, std::mem::take(&mut parts.draw_visits));
    if parts.bot > 0.0 {
        result.merge(parts);
    }
    result
}

#[derive(Clone, Copy)]
enum Status {
    Waiting(usize),
    Seated(f64),
}

#[derive(Clone, Copy)]
struct Ticket {
    from: f64,
    to: f64,
    status: Status,
}

#[derive(Clone, Copy)]
struct Attachment {
    visit: RoomVisit,
    clock: AttemptClock,
    arrived_s: f64,
    deadline: Option<(usize, bool)>,
    lead: bool,
}

#[derive(Clone, Copy)]
pub(super) struct HeldExpiry {
    pub(super) visit: RoomVisit,
    pub(super) entered: usize,
}

#[derive(Clone, Copy)]
struct Poll {
    waiting: HeldExpiry,
    expires_at: Option<usize>,
    on_arrival: bool,
}

#[derive(Clone, Copy)]
struct RankSpan {
    from: f64,
    to: f64,
    rank: f64,
}

/// Fair-timestamp rank is assigned on first contact and survives seat removal.
#[derive(Default)]
struct Ranks {
    next: f64,
    spans: BTreeMap<RoomAccount, Vec<RankSpan>>,
}

impl Ranks {
    fn remember(&mut self, visit: RoomVisit) {
        let spans = self.spans.entry(visit.account()).or_default();
        let mut from = visit.from;
        let mut added = Vec::new();
        let start = spans.partition_point(|span| span.to <= from);
        for span in &spans[start..] {
            if span.from >= visit.to {
                break;
            }
            if from < span.from {
                added.push(RankSpan {
                    from,
                    to: span.from,
                    rank: self.next,
                });
                self.next += span.from - from;
            }
            from = from.max(span.to);
        }
        if from < visit.to {
            added.push(RankSpan {
                from,
                to: visit.to,
                rank: self.next,
            });
            self.next += visit.to - from;
        }
        for span in added {
            let index = spans.partition_point(|current| current.from < span.from);
            spans.insert(index, span);
        }
    }

    fn partition(&self, visit: RoomVisit, budget: f64, mut emit: impl FnMut(RoomVisit, bool)) {
        let spans = &self.spans[&visit.account()];
        let start = spans.partition_point(|span| span.to <= visit.from);
        for span in &spans[start..] {
            if span.from >= visit.to {
                break;
            }
            let from = span.from.max(visit.from);
            let to = span.to.min(visit.to);
            let boundary = (span.from + budget - span.rank).clamp(from, to);
            if boundary > from {
                emit(
                    RoomVisit {
                        from,
                        to: boundary,
                        ..visit
                    },
                    true,
                );
            }
            if boundary < to {
                emit(
                    RoomVisit {
                        from: boundary,
                        to,
                        ..visit
                    },
                    false,
                );
            }
        }
    }
}

#[derive(Default)]
pub(in crate::flow) struct RoomTickets {
    /// Disjoint, ordered by range start within an original buyer cohort.
    tickets: BTreeMap<RoomAccount, Vec<Ticket>>,
    attached: BTreeMap<RoomAccount, Vec<Attachment>>,
    expirations: BTreeMap<usize, Vec<RoomVisit>>,
    /// Tick and whether admission is processed first on the same tick.
    abandonments: BTreeMap<(usize, bool), Vec<HeldExpiry>>,
    poll_period: Option<usize>,
    polls: BTreeMap<usize, Vec<Poll>>,
    ranks: Option<Ranks>,
}

impl RoomTickets {
    pub(in crate::flow) fn bot_seats(
        &self,
        visit: BotVisit,
        now_ns: u64,
    ) -> (Vec<BotVisit>, Vec<BotVisit>) {
        let mut seated = Vec::new();
        let mut unseated = Vec::new();
        self.partition(visit.into(), |part, status| {
            let packet = BotVisit {
                from: part.from,
                to: part.to,
                ..visit
            };
            if matches!(status, Some(Status::Seated(until)) if (until * 1e9).round() as u64 > now_ns) {
                seated.push(packet);
            } else {
                unseated.push(packet);
            }
        });
        (seated, unseated)
    }

    pub(super) fn with_polling(period: usize, fair: bool) -> Self {
        Self {
            poll_period: Some(period),
            ranks: fair.then(Ranks::default),
            ..Self::default()
        }
    }

    pub(super) fn polls_attempts(&self) -> bool {
        self.poll_period.is_some()
    }

    /// Existing tickets absorb overlapping attempts without spending another slot.
    pub(super) fn enter(
        &mut self,
        sends: &mut Sends,
        k: usize,
        now_s: f64,
        deadline: Option<(usize, bool)>,
    ) -> Sends {
        let mut seated = Vec::new();
        let mut waiting = Vec::new();
        for visit in take_visits(sends) {
            let mut first = Vec::new();
            let mut attachments = Vec::new();
            self.partition(visit, |mut part, status| match status {
                Some(Status::Seated(until)) => {
                    part.room_until_s = until;
                    seated.push(part);
                }
                Some(Status::Waiting(entered)) => {
                    if !part.timed_out() {
                        attachments.push((part, entered));
                    }
                }
                None => first.push(part),
            });
            for (part, entered) in attachments {
                self.hold(
                    part,
                    match part.attempt {
                        RoomAttempt::Buyer(visit) => sends.clock(visit.try_ix),
                        RoomAttempt::Bot(_) => AttemptClock::default(),
                    },
                    now_s,
                    (entered, k),
                    if matches!(part.attempt, RoomAttempt::Buyer(_)) {
                        deadline
                    } else {
                        None
                    },
                    false,
                );
            }
            for mut part in first {
                part.room_until_s = 0.0;
                if let Some(ranks) = &mut self.ranks {
                    ranks.remember(part);
                }
                if !part.timed_out() {
                    self.replace(part, Some(Status::Waiting(k)));
                }
                waiting.push(part);
            }
        }
        let entering = room_sends(sends, waiting);
        *sends = room_sends(sends, seated);
        entering
    }

    fn hold(
        &mut self,
        visit: RoomVisit,
        clock: AttemptClock,
        arrived_s: f64,
        (entered, k): (usize, usize),
        deadline: Option<(usize, bool)>,
        lead: bool,
    ) {
        let waiting = HeldExpiry { visit, entered };
        if let Some(deadline) = deadline {
            self.abandonments.entry(deadline).or_default().push(waiting);
        }
        if let Some(period) = self.poll_period {
            if !lead {
                self.polls.entry(k).or_default().push(Poll {
                    waiting,
                    expires_at: None,
                    on_arrival: true,
                });
            }
            let first = k.saturating_add(period);
            if deadline.is_none_or(|(at, _)| first <= at) {
                self.polls.entry(first).or_default().push(Poll {
                    waiting,
                    expires_at: deadline.map(|(at, _)| at),
                    on_arrival: false,
                });
            }
        }
        self.attached
            .entry(visit.account())
            .or_default()
            .push(Attachment {
                visit,
                clock,
                arrived_s,
                deadline,
                lead,
            });
    }

    /// Save the representative packet too when its ticket has a patience deadline.
    pub(super) fn hold_leads(
        &mut self,
        sends: &Sends,
        k: usize,
        now_s: f64,
        deadline: Option<(usize, bool)>,
    ) {
        if deadline.is_none() && !self.polls_attempts() {
            return;
        }
        for &visit in &sends.draw_visits {
            self.hold(
                visit.into(),
                sends.clock(visit.try_ix),
                now_s,
                (k, k),
                deadline,
                true,
            );
        }
        for &visit in &sends.bot_visits {
            self.hold(
                visit.into(),
                AttemptClock::default(),
                now_s,
                (k, k),
                None,
                true,
            );
        }
    }

    /// Admit in poll order, using the original rank for fair-timestamp eligibility.
    pub(super) fn poll(
        &mut self,
        k: usize,
        mut capacity: f64,
        budget: f64,
        until_s: f64,
    ) -> Vec<HeldExpiry> {
        let mut admitted = Vec::new();
        let Some(period) = self.poll_period else {
            return admitted;
        };
        for poll in self.polls.remove(&k).into_iter().flatten() {
            let mut waiting = Vec::new();
            self.partition(poll.waiting.visit, |part, status| {
                if matches!(status, Some(Status::Waiting(entered)) if entered == poll.waiting.entered) {
                    waiting.push(part);
                }
            });
            let next = k.saturating_add(period);
            for visit in waiting {
                let (eligible, _) = self.partition_ranks([visit], budget);
                for part in eligible {
                    let share = (capacity / part.mass()).clamp(0.0, 1.0);
                    if let Some(part) = part.slice(0.0, share) {
                        self.replace(part, Some(Status::Seated(until_s)));
                        capacity -= part.mass();
                        admitted.push(HeldExpiry {
                            visit: part,
                            ..poll.waiting
                        });
                    }
                }
                // Later polls are scheduled after the deadline event on a tie.
                if !poll.on_arrival && poll.expires_at.is_none_or(|at| next < at) {
                    let waiting = HeldExpiry {
                        visit,
                        ..poll.waiting
                    };
                    self.polls
                        .entry(next)
                        .or_default()
                        .push(Poll { waiting, ..poll });
                }
            }
        }
        admitted
    }

    pub(super) fn partition_ranks(
        &self,
        visits: impl IntoIterator<Item = RoomVisit>,
        budget: f64,
    ) -> (Vec<RoomVisit>, Vec<RoomVisit>) {
        let Some(ranks) = &self.ranks else {
            return (visits.into_iter().collect(), Vec::new());
        };
        let mut admitted = Vec::new();
        let mut waiting = Vec::new();
        for visit in visits {
            ranks.partition(visit, budget, |part, eligible| {
                if eligible {
                    admitted.push(part);
                } else {
                    waiting.push(part);
                }
            });
        }
        (admitted, waiting)
    }

    /// Expire attempts independently. An empty ticket reports its original queue position.
    pub(super) fn abandon(&mut self, phase: (usize, bool)) -> (f64, Vec<HeldExpiry>) {
        let mut expired = Vec::new();
        for due in self.abandonments.remove(&phase).into_iter().flatten() {
            self.partition(due.visit, |part, status| {
                if matches!(status, Some(Status::Waiting(entered)) if entered == due.entered) {
                    expired.push(HeldExpiry {
                        visit: part,
                        entered: due.entered,
                    });
                }
            });
        }
        let attempts = expired.iter().map(|item| item.visit.mass()).sum();
        let mut empty = Vec::new();
        for item in expired {
            let mut uncovered = item.visit;
            let mut live: Vec<_> = self
                .attached
                .get(&uncovered.account())
                .into_iter()
                .flatten()
                .filter(|held| held.deadline.is_none_or(|at| at > phase))
                .map(|held| held.visit)
                .filter(|held| held.from < uncovered.to && held.to > uncovered.from)
                .collect();
            live.sort_unstable_by(|a, b| a.from.total_cmp(&b.from));
            for visit in live {
                if uncovered.from < visit.from {
                    let part = RoomVisit {
                        to: visit.from,
                        ..uncovered
                    };
                    self.remove_waiting(part, item.entered, &mut empty);
                }
                uncovered.from = uncovered.from.max(visit.to);
                if uncovered.from >= uncovered.to {
                    break;
                }
            }
            if uncovered.from < uncovered.to {
                self.remove_waiting(uncovered, item.entered, &mut empty);
            }
            if let Some(attached) = self.attached.get_mut(&uncovered.account()) {
                attached.retain(|held| held.deadline.is_none_or(|at| at > phase));
                if attached.is_empty() {
                    self.attached.remove(&uncovered.account());
                }
            }
        }
        (attempts, empty)
    }

    fn remove_waiting(&mut self, visit: RoomVisit, entered: usize, out: &mut Vec<HeldExpiry>) {
        let mut parts = Vec::new();
        self.partition(visit, |part, status| {
            if matches!(status, Some(Status::Waiting(since)) if since == entered) {
                parts.push(part);
            }
        });
        for part in parts {
            self.replace(part, None);
            out.push(HeldExpiry {
                visit: part,
                entered,
            });
        }
    }

    pub(super) fn admit(
        &mut self,
        sends: &mut Sends,
        now_s: f64,
        expires_at: usize,
        until_s: f64,
        held_leads: bool,
    ) {
        let mut release = Vec::new();
        for visit in sends
            .draw_visits
            .iter()
            .copied()
            .map(RoomVisit::from)
            .chain(sends.bot_visits.iter().copied().map(RoomVisit::from))
        {
            self.replace(visit, Some(Status::Seated(until_s)));
            self.expirations.entry(expires_at).or_default().push(visit);
            if let Some(attached) = self.attached.get_mut(&visit.account()) {
                let mut remaining = Vec::new();
                for item in attached.drain(..) {
                    let from = item.visit.from.max(visit.from);
                    let to = item.visit.to.min(visit.to);
                    if from >= to {
                        remaining.push(item);
                        continue;
                    }
                    if item.visit.from < from {
                        remaining.push(Attachment {
                            visit: RoomVisit {
                                to: from,
                                ..item.visit
                            },
                            ..item
                        });
                    }
                    if to < item.visit.to {
                        remaining.push(Attachment {
                            visit: RoomVisit {
                                from: to,
                                ..item.visit
                            },
                            ..item
                        });
                    }
                    release.push(Attachment {
                        visit: RoomVisit {
                            from,
                            to,
                            room_until_s: until_s,
                            ..item.visit
                        },
                        ..item
                    });
                }
                *attached = remaining;
                if attached.is_empty() {
                    self.attached.remove(&visit.account());
                }
            }
        }
        if held_leads {
            *sends = Sends::default();
            // The representative entered before any attachment on the same tick.
            release.sort_by(|a, b| {
                a.arrived_s
                    .total_cmp(&b.arrived_s)
                    .then_with(|| b.lead.cmp(&a.lead))
            });
        }
        for item in release {
            let mut packet = room_sends(&Sends::default(), vec![item.visit]);
            if let RoomAttempt::Buyer(visit) = item.visit.attempt
                && visit.try_ix < MAX_TRIES
            {
                let a = visit.try_ix;
                packet.age_s[a] = item.clock.prior_s + now_s - item.arrived_s;
                packet.refresh_used[a] = item.clock.refresh_used;
                packet.refresh_suppressed[a] = 1.0;
                packet.suppressed_refresh_used[a] = item.clock.refresh_used;
            }
            sends.merge(packet);
        }
    }

    pub(super) fn depart(&mut self, k: usize, now_s: f64, closed: &[RoomVisit]) -> (f64, f64) {
        let expired = self
            .expirations
            .remove(&k)
            .into_iter()
            .flatten()
            .map(|visit| self.unseat(visit, |until| until <= now_s))
            .sum();
        let ended = closed
            .iter()
            .map(|&visit| self.unseat(visit, |_| true))
            .sum();
        (expired, ended)
    }

    fn unseat(&mut self, visit: RoomVisit, matches: impl Fn(f64) -> bool) -> f64 {
        let mut ended = Vec::new();
        self.partition(visit, |part, status| {
            if let Some(Status::Seated(until)) = status
                && matches(until)
            {
                ended.push(part);
            }
        });
        let mass = ended.iter().map(|part| part.mass()).sum();
        for part in ended {
            self.replace(part, None);
        }
        mass
    }

    fn partition(&self, mut visit: RoomVisit, mut emit: impl FnMut(RoomVisit, Option<Status>)) {
        if let Some(tickets) = self.tickets.get(&visit.account()) {
            let start = tickets.partition_point(|t| t.to <= visit.from);
            for ticket in &tickets[start..] {
                if ticket.from >= visit.to {
                    break;
                }
                if ticket.from > visit.from {
                    emit(
                        RoomVisit {
                            to: ticket.from,
                            ..visit
                        },
                        None,
                    );
                    visit.from = ticket.from;
                }
                let to = ticket.to.min(visit.to);
                emit(RoomVisit { to, ..visit }, Some(ticket.status));
                visit.from = to;
            }
        }
        if visit.from < visit.to {
            emit(visit, None);
        }
    }

    fn replace(&mut self, visit: RoomVisit, status: Option<Status>) {
        let tickets = self.tickets.entry(visit.account()).or_default();
        let start = tickets.partition_point(|t| t.to <= visit.from);
        let end = tickets.partition_point(|t| t.from < visit.to);
        let before = tickets.get(start).and_then(|ticket| {
            (ticket.from < visit.from).then_some(Ticket {
                to: visit.from,
                ..*ticket
            })
        });
        let after = (start < end).then(|| tickets[end - 1]).and_then(|ticket| {
            (ticket.to > visit.to).then_some(Ticket {
                from: visit.to,
                ..ticket
            })
        });
        let replacement = status.map(|status| Ticket {
            from: visit.from,
            to: visit.to,
            status,
        });
        tickets.splice(
            start..end,
            before.into_iter().chain(replacement).chain(after),
        );
        if tickets.is_empty() {
            self.tickets.remove(&visit.account());
        }
    }
}
