//! Design and scenario validation, the role table and the capability matrix.
//! Rules run in a fixed order, so the first error for a given input is stable.

use std::collections::BTreeMap;

use failcraft_schema::{
    Backoff, BoxConfig, CheckoutConfig, Dist, FlashSaleParams, Ident, Isolation, LbAlgorithm,
    PaymentConfig, PerUserLimitCheck, PostgresConfig, RetryPolicy, Role, StockStrategy,
};

/// u64 JSON fields must stay <= 2^53-1 (JavaScript number precision).
const MAX_JS_INT: u64 = (1 << 53) - 1;
const MAX_POOL_TOTAL: u64 = 100_000;
const MAX_BUYERS: u32 = 5_000_000;
const MAX_LB_CHAIN: u32 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Buyers,
    LoadBalancer,
    Checkout,
    Postgres,
    Payment,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Buyers => "buyers",
            Kind::LoadBalancer => "load_balancer",
            Kind::Checkout => "checkout",
            Kind::Postgres => "postgres",
            Kind::Payment => "payment",
        }
    }
    fn of(c: &BoxConfig) -> Kind {
        match c {
            BoxConfig::Buyers {} => Kind::Buyers,
            BoxConfig::LoadBalancer { .. } => Kind::LoadBalancer,
            BoxConfig::Checkout(_) => Kind::Checkout,
            BoxConfig::Postgres(_) => Kind::Postgres,
            BoxConfig::Payment(_) => Kind::Payment,
        }
    }
}

fn role_name(r: Role) -> &'static str {
    match r {
        Role::Http => "http",
        Role::StockStore => "stock_store",
        Role::PaymentProvider => "payment_provider",
    }
}

fn isolation_name(i: Isolation) -> &'static str {
    match i {
        Isolation::ReadCommitted => "read_committed",
        Isolation::RepeatableRead => "repeatable_read",
        Isolation::Serializable => "serializable",
    }
}

fn strategy_tag(s: &StockStrategy) -> &'static str {
    match s {
        StockStrategy::NaiveRmw {} => "naive_rmw",
        StockStrategy::SelectForUpdate {} => "select_for_update",
        StockStrategy::Optimistic { .. } => "optimistic",
        StockStrategy::ConditionalUpdate {} => "conditional_update",
    }
}

/// Allowed (from kind, role, to kind) links.
const ROLE_TABLE: &[(Kind, Role, Kind)] = &[
    (Kind::Buyers, Role::Http, Kind::LoadBalancer),
    (Kind::Buyers, Role::Http, Kind::Checkout),
    (Kind::LoadBalancer, Role::Http, Kind::LoadBalancer),
    (Kind::LoadBalancer, Role::Http, Kind::Checkout),
    (Kind::Checkout, Role::StockStore, Kind::Postgres),
    (Kind::Checkout, Role::PaymentProvider, Kind::Payment),
];

/// What a box kind supports. P2b appends rows.
pub struct Capability {
    kind: Kind,
    pub strategies: &'static [&'static str],
    pub isolations: &'static [Isolation],
}

impl Capability {
    pub fn kind_name(&self) -> &'static str {
        self.kind.name()
    }
}

pub const CAPABILITIES: &[Capability] = &[Capability {
    kind: Kind::Postgres,
    strategies: &[
        "naive_rmw",
        "select_for_update",
        "optimistic",
        "conditional_update",
    ],
    isolations: &[
        Isolation::ReadCommitted,
        Isolation::RepeatableRead,
        Isolation::Serializable,
    ],
}];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// Index into `Topology::lbs`.
    Lb(usize),
    Replica {
        /// Index into `Topology::checkouts`.
        checkout: usize,
        replica: u32,
    },
}

#[derive(Clone, Debug)]
pub struct CheckoutTopo {
    pub box_ix: usize,
    pub cfg: CheckoutConfig,
    /// Index into `Topology::stores`.
    pub store: usize,
    /// Index into `Topology::payments`.
    pub payment: Option<usize>,
}

#[derive(Clone, Debug)]
pub struct LbTopo {
    pub box_ix: usize,
    pub algorithm: LbAlgorithm,
    /// Link declaration order; a checkout contributes each replica, a nested LB one target.
    pub targets: Vec<Target>,
}

#[derive(Clone, Debug)]
pub struct Topology {
    /// Box index of the buyers box.
    pub buyers: usize,
    pub checkouts: Vec<CheckoutTopo>,
    pub stores: Vec<(usize, PostgresConfig)>,
    pub payments: Vec<(usize, PaymentConfig)>,
    pub lbs: Vec<LbTopo>,
    /// Where buyers send requests. A checkout front is `Replica { replica: 0 }`; the model
    /// round-robins across all of that checkout's replicas.
    pub front: Target,
    /// Indexed by box index.
    pub box_ids: Vec<Ident>,
}

fn positive(who: &str, field: &str, v: u32) -> Result<(), String> {
    if v == 0 {
        return Err(format!("{who}: {field} must be > 0"));
    }
    Ok(())
}

fn prob(who: &str, field: &str, p: f64) -> Result<(), String> {
    if !(0.0..=1.0).contains(&p) {
        return Err(format!("{who}: {field} must be in [0, 1]"));
    }
    Ok(())
}

fn dist(who: &str, field: &str, d: &Dist) -> Result<(), String> {
    let caps: &[(&str, u64)] = match *d {
        Dist::Constant { ns } => &[("ns", ns)],
        Dist::Uniform { min_ns, max_ns } => &[("min_ns", min_ns), ("max_ns", max_ns)],
        Dist::Exponential { mean_ns } => &[("mean_ns", mean_ns)],
        Dist::LogNormal { median_ns, sigma } => {
            if !sigma.is_finite() || sigma < 0.0 {
                return Err(format!("{who}: {field}.sigma must be finite and ≥ 0"));
            }
            &[("median_ns", median_ns)]
        }
    };
    for &(name, v) in caps {
        if v > MAX_JS_INT {
            return Err(format!("{who}: {field}.{name} must be ≤ {MAX_JS_INT}"));
        }
    }
    Ok(())
}

fn retry(who: &str, field: &str, r: &RetryPolicy) -> Result<(), String> {
    positive(who, &format!("{field}.max_attempts"), r.max_attempts)?;
    if let Backoff::Exponential { base_ms, cap_ms } | Backoff::FullJitter { base_ms, cap_ms } =
        r.backoff
        && base_ms > cap_ms
    {
        return Err(format!("{who}: {field}.backoff base_ms must be ≤ cap_ms"));
    }
    Ok(())
}

fn check_postgres(id: &str, c: &PostgresConfig) -> Result<(), String> {
    let cap = CAPABILITIES
        .iter()
        .find(|c| c.kind == Kind::Postgres)
        .ok_or("postgres capability missing")?;
    let tag = strategy_tag(&c.strategy);
    if !cap.strategies.contains(&tag) {
        return Err(format!("{id}: strategy {tag} not supported by postgres"));
    }
    if !cap.isolations.contains(&c.isolation) {
        let iso = isolation_name(c.isolation);
        return Err(format!("{id}: isolation {iso} not supported by postgres"));
    }
    positive(id, "max_connections", c.max_connections)?;
    positive(id, "cpu_cores", c.cpu_cores)?;
    dist(id, "stmt_time", &c.stmt_time)?;
    dist(id, "commit_time", &c.commit_time)
}

fn check_checkout(id: &str, c: &CheckoutConfig) -> Result<(), String> {
    positive(id, "replicas", c.replicas)?;
    positive(id, "threads_per_replica", c.threads_per_replica)?;
    positive(id, "pool_size", c.pool_size)?;
    positive(id, "db_timeout_ms", c.db_timeout_ms)?;
    retry(id, "retry", &c.retry)?;
    dist(id, "app_time", &c.app_time)?;
    if u64::from(c.replicas) * u64::from(c.pool_size) > MAX_POOL_TOTAL {
        return Err(format!(
            "{id}: replicas × pool_size must be ≤ {MAX_POOL_TOTAL}"
        ));
    }
    Ok(())
}

fn check_payment(id: &str, c: &PaymentConfig) -> Result<(), String> {
    positive(id, "timeout_ms", c.timeout_ms)?;
    prob(id, "fail_prob", c.fail_prob)?;
    dist(id, "latency", &c.latency)
}

fn check_scenario(p: &FlashSaleParams) -> Result<(), String> {
    use failcraft_schema::Arrival;
    let s = &p.scenario;
    let b = &s.buyers;
    if s.skus.is_empty() {
        return Err("scenario: skus must not be empty".into());
    }
    positive("scenario", "buyers.count", b.count)?;
    if b.count > MAX_BUYERS {
        return Err(format!("scenario: buyers.count must be ≤ {MAX_BUYERS}"));
    }
    positive("scenario", "buyers.timeout_ms", b.timeout_ms)?;
    match b.arrival {
        Arrival::Spike { window_ms } | Arrival::Uniform { window_ms } => {
            positive("scenario", "buyers.arrival.window_ms", window_ms)?
        }
        Arrival::Waves {
            count, window_ms, ..
        } => {
            positive("scenario", "buyers.arrival.count", count)?;
            positive("scenario", "buyers.arrival.window_ms", window_ms)?;
        }
    }
    prob("scenario", "buyers.double_click_prob", b.double_click_prob)?;
    dist(
        "scenario",
        "buyers.double_click_delay",
        &b.double_click_delay,
    )?;
    dist("scenario", "buyers.think_time", &b.think_time)?;
    retry("scenario", "buyers.retry", &b.retry)?;
    let mut seen = BTreeMap::new();
    for sku in &s.skus {
        if seen.insert(sku.id.as_str(), ()).is_some() {
            return Err(format!("scenario: duplicate sku id {}", sku.id.as_str()));
        }
        if sku.stock > MAX_JS_INT {
            return Err(format!(
                "scenario: sku {} stock must be ≤ {MAX_JS_INT}",
                sku.id.as_str()
            ));
        }
    }
    Ok(())
}

/// Longest chain of LBs below each box, or `Err(box)` for a box on an http cycle.
/// Iterative DFS: children finish before their parents, so a parent's depth is final.
fn lb_depths(kinds: &[Kind], http: &[Vec<usize>]) -> Result<Vec<u32>, usize> {
    let mut state = vec![0u8; kinds.len()]; // 0 new, 1 on the stack, 2 done
    let mut depth = vec![0u32; kinds.len()];
    for root in 0..kinds.len() {
        if state[root] != 0 {
            continue;
        }
        state[root] = 1;
        let mut stack = vec![(root, 0usize)];
        while let Some(top) = stack.last_mut() {
            let (v, i) = *top;
            if let Some(&w) = http[v].get(i) {
                top.1 += 1;
                match state[w] {
                    1 => return Err(w),
                    0 => {
                        state[w] = 1;
                        stack.push((w, 0));
                    }
                    _ => {}
                }
            } else {
                let below = http[v].iter().map(|&w| depth[w]).max().unwrap_or(0);
                depth[v] = below + u32::from(kinds[v] == Kind::LoadBalancer);
                state[v] = 2;
                stack.pop();
            }
        }
    }
    Ok(depth)
}

pub fn validate(p: &FlashSaleParams) -> Result<Topology, String> {
    let boxes = &p.design.boxes;
    let n = boxes.len();
    let id = |i: usize| boxes[i].id.as_str();
    let kinds: Vec<Kind> = boxes.iter().map(|b| Kind::of(&b.config)).collect();

    let mut ix = BTreeMap::new();
    for (i, b) in boxes.iter().enumerate() {
        if ix.insert(b.id.as_str(), i).is_some() {
            return Err(format!("{}: duplicate box id", b.id.as_str()));
        }
    }

    let mut links = Vec::with_capacity(p.design.links.len()); // (from, to, role)
    for l in &p.design.links {
        let find = |x: &Ident| {
            ix.get(x.as_str()).copied().ok_or_else(|| {
                format!(
                    "link {}->{}: unknown box {}",
                    l.from.as_str(),
                    l.to.as_str(),
                    x.as_str()
                )
            })
        };
        links.push((find(&l.from)?, find(&l.to)?, l.role));
    }
    for &(f, t, role) in &links {
        if !ROLE_TABLE.contains(&(kinds[f], role, kinds[t])) {
            return Err(format!(
                "{}: {} link to {} ({}) not allowed",
                id(f),
                role_name(role),
                id(t),
                kinds[t].name()
            ));
        }
    }

    let buyers_boxes: Vec<usize> = (0..n).filter(|&i| kinds[i] == Kind::Buyers).collect();
    let [buyers] = buyers_boxes[..] else {
        return Err(format!(
            "design: expected exactly one buyers box, found {}",
            buyers_boxes.len()
        ));
    };

    let out = |from: usize, role: Role| -> Vec<usize> {
        links
            .iter()
            .filter(|&&(f, _, r)| f == from && r == role)
            .map(|&(_, t, _)| t)
            .collect()
    };
    let http: Vec<Vec<usize>> = (0..n).map(|i| out(i, Role::Http)).collect();

    let [front_box] = http[buyers][..] else {
        return Err(format!("{}: needs exactly one http link", id(buyers)));
    };
    for i in (0..n).filter(|&i| kinds[i] == Kind::LoadBalancer) {
        if http[i].is_empty() {
            return Err(format!("{}: needs at least one http target", id(i)));
        }
    }

    // Cycles first: a cycle is a chain of unbounded length, so it must not hit the depth rule.
    let depth =
        lb_depths(&kinds, &http).map_err(|v| format!("{}: http links form a cycle", id(v)))?;
    if depth[front_box] > MAX_LB_CHAIN {
        return Err(format!(
            "{}: more than {MAX_LB_CHAIN} load balancers in a chain",
            id(front_box)
        ));
    }

    let mut reached = vec![false; n];
    let mut stack = vec![buyers];
    while let Some(v) = stack.pop() {
        if !std::mem::replace(&mut reached[v], true) {
            stack.extend(&http[v]);
        }
    }
    for i in (0..n).filter(|&i| kinds[i] == Kind::Checkout) {
        if !reached[i] {
            return Err(format!("{}: not reachable from buyers", id(i)));
        }
        if out(i, Role::StockStore).len() != 1 {
            return Err(format!("{}: needs exactly one stock_store link", id(i)));
        }
        if out(i, Role::PaymentProvider).len() > 1 {
            return Err(format!("{}: at most one payment_provider link", id(i)));
        }
    }

    for (i, b) in boxes.iter().enumerate() {
        match &b.config {
            BoxConfig::Postgres(c) => check_postgres(id(i), c)?,
            BoxConfig::Checkout(c) => check_checkout(id(i), c)?,
            BoxConfig::Payment(c) => check_payment(id(i), c)?,
            BoxConfig::Buyers {} | BoxConfig::LoadBalancer { .. } => {}
        }
    }
    check_scenario(p)?;
    for (i, b) in boxes.iter().enumerate() {
        if let BoxConfig::Checkout(c) = &b.config
            && c.per_user_limit_check == PerUserLimitCheck::UniqueConstraint
            && p.scenario.skus.iter().any(|s| s.per_user_limit != Some(1))
        {
            return Err(format!(
                "{}: unique_constraint requires per_user_limit 1 on every sku",
                id(i)
            ));
        }
    }

    // Valid: build the topology. `slot[i]` is box i's index within its own kind's list.
    let mut counts = BTreeMap::new();
    let slot: Vec<usize> = kinds
        .iter()
        .map(|&k| {
            let c = counts.entry(k.name()).or_insert(0usize);
            *c += 1;
            *c - 1
        })
        .collect();
    let target = |i: usize| -> Vec<Target> {
        match &boxes[i].config {
            BoxConfig::Checkout(c) => (0..c.replicas)
                .map(|replica| Target::Replica {
                    checkout: slot[i],
                    replica,
                })
                .collect(),
            _ => vec![Target::Lb(slot[i])],
        }
    };
    let (mut checkouts, mut stores, mut payments, mut lbs) = (vec![], vec![], vec![], vec![]);
    for (i, b) in boxes.iter().enumerate() {
        match &b.config {
            BoxConfig::Checkout(cfg) => checkouts.push(CheckoutTopo {
                box_ix: i,
                cfg: cfg.clone(),
                store: slot[out(i, Role::StockStore)[0]],
                payment: out(i, Role::PaymentProvider).first().map(|&t| slot[t]),
            }),
            BoxConfig::Postgres(c) => stores.push((i, c.clone())),
            BoxConfig::Payment(c) => payments.push((i, c.clone())),
            BoxConfig::LoadBalancer { algorithm } => lbs.push(LbTopo {
                box_ix: i,
                algorithm: *algorithm,
                targets: http[i].iter().flat_map(|&t| target(t)).collect(),
            }),
            BoxConfig::Buyers {} => {}
        }
    }
    Ok(Topology {
        buyers,
        checkouts,
        stores,
        payments,
        lbs,
        front: target(front_box)[0],
        box_ids: boxes.iter().map(|b| b.id.clone()).collect(),
    })
}
