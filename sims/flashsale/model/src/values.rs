//! Per-kind value checks (graph rule 12): positives, probabilities, distributions and caps.

use failcraft_schema::{
    Backoff, BoxConfig, Broker, Capture, CheckoutConfig, Dist, DsqlFlavor, FilterAction, GcPause,
    NosqlFlavor, OutboxMode, PaymentConfig, PendingMode, PoolerFlavor, QueueTech, RateAlgorithm,
    RateScope, Replication, RetryPolicy, StockStrategy, Webhooks, WorkerConfig,
};

/// u64 JSON fields must stay <= 2^53-1 (JavaScript number precision).
pub(crate) const MAX_JS_INT: u64 = (1 << 53) - 1;
pub(crate) const MAX_POOL_TOTAL: u64 = 100_000;
const MAX_BUCKETS: u32 = 1024;
const MAX_BATCH: u32 = 4096;
const MAX_PARTITIONS: u32 = 1024;
const MAX_REPLICATION_REPLICAS: u32 = 8;
const MAX_WORKER_SLOTS: u64 = 100_000;
/// D8: each node is a FIFO core pool built in `init`.
const MAX_NODES: u32 = 1024;

pub(crate) fn positive(who: &str, field: &str, v: u32) -> Result<(), String> {
    if v == 0 {
        return Err(format!("{who}: {field} must be > 0"));
    }
    Ok(())
}

pub(crate) fn prob(who: &str, field: &str, p: f64) -> Result<(), String> {
    if !(0.0..=1.0).contains(&p) {
        return Err(format!("{who}: {field} must be in [0, 1]"));
    }
    Ok(())
}

pub(crate) fn dist(who: &str, field: &str, d: &Dist) -> Result<(), String> {
    let caps: &[(&str, u64)] = match *d {
        Dist::Constant { ns } => &[("ns", ns)],
        Dist::Uniform { min_ns, max_ns } => {
            if min_ns > max_ns {
                return Err(format!("{who}: {field}.min_ns must be ≤ max_ns"));
            }
            &[("min_ns", min_ns), ("max_ns", max_ns)]
        }
        Dist::Exponential { mean_ns } => &[("mean_ns", mean_ns)],
        Dist::LogNormal { median_ns, sigma } => {
            // exp(σ²/2) is the flow's mean factor; past 5 it overflows to inf/NaN latencies
            if !sigma.is_finite() || !(0.0..=5.0).contains(&sigma) {
                return Err(format!("{who}: {field}.sigma must be in [0, 5]"));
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

pub(crate) fn retry(who: &str, field: &str, r: &RetryPolicy) -> Result<(), String> {
    positive(who, &format!("{field}.max_attempts"), r.max_attempts)?;
    if let Backoff::Exponential { base_ms, cap_ms }
    | Backoff::FullJitter { base_ms, cap_ms }
    | Backoff::DecorrelatedJitter { base_ms, cap_ms } = r.backoff
        && base_ms > cap_ms
    {
        return Err(format!("{who}: {field}.backoff base_ms must be ≤ cap_ms"));
    }
    Ok(())
}

pub(crate) fn range(who: &str, field: &str, v: u32, min: u32, max: u32) -> Result<(), String> {
    if v < min || v > max {
        return Err(format!("{who}: {field} must be in {min}..={max}"));
    }
    Ok(())
}

fn cap(who: &str, field: &str, v: u32, max: u32) -> Result<(), String> {
    if v > max {
        return Err(format!("{who}: {field} must be ≤ {max}"));
    }
    Ok(())
}

fn strategy(id: &str, s: &StockStrategy) -> Result<(), String> {
    match *s {
        StockStrategy::GroupCommit { max_batch, .. } => {
            positive(id, "strategy.max_batch", max_batch)?;
            cap(id, "strategy.max_batch", max_batch, MAX_BATCH)
        }
        StockStrategy::Bucketed { buckets, probes } => {
            positive(id, "strategy.buckets", buckets)?;
            positive(id, "strategy.probes", probes)?;
            cap(id, "strategy.buckets", buckets, MAX_BUCKETS)?;
            if probes > buckets {
                return Err(format!("{id}: strategy.probes must be ≤ strategy.buckets"));
            }
            Ok(())
        }
        StockStrategy::RedisLock { ttl_ms, .. } => positive(id, "strategy.ttl_ms", ttl_ms),
        _ => Ok(()),
    }
}

fn replication(id: &str, r: &Replication) -> Result<(), String> {
    if let Some((replicas, lag)) = r.parts() {
        positive(id, "replication.replicas", replicas)?;
        cap(
            id,
            "replication.replicas",
            replicas,
            MAX_REPLICATION_REPLICAS,
        )?;
        dist(id, "replication.lag", lag)?;
    }
    Ok(())
}

fn checkout(id: &str, c: &CheckoutConfig) -> Result<(), String> {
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
    if let GcPause::Pauses { prob: p, duration } = &c.gc_pause {
        prob(id, "gc_pause.prob", *p)?;
        dist(id, "gc_pause.duration", duration)?;
    }
    retry(id, "payment_retry", &c.payment_retry)
}

fn payment(id: &str, c: &PaymentConfig) -> Result<(), String> {
    positive(id, "timeout_ms", c.timeout_ms)?;
    prob(id, "fail_prob", c.fail_prob)?;
    dist(id, "latency", &c.latency)?;
    prob(id, "error_prob", c.error_prob)?;
    prob(id, "unknown_outcome_prob", c.unknown_outcome_prob)?;
    if let Capture::Delayed {
        after_ms,
        auto_void_ms,
    } = c.capture
    {
        positive(id, "capture.after_ms", after_ms)?;
        positive(id, "capture.auto_void_ms", auto_void_ms)?;
    }
    if let PendingMode::On {
        prob: p,
        settle,
        settle_fail_prob,
        status_check,
    } = &c.pending
    {
        prob(id, "pending.prob", *p)?;
        dist(id, "pending.settle", settle)?;
        prob(id, "pending.settle_fail_prob", *settle_fail_prob)?;
        positive(
            id,
            "pending.status_check.first_after_ms",
            status_check.first_after_ms,
        )?;
        positive(
            id,
            "pending.status_check.interval_ms",
            status_check.interval_ms,
        )?;
    }
    if let Webhooks::On {
        delay,
        duplicate_prob,
        late_auth_prob,
        late_auth_delay,
    } = &c.webhooks
    {
        dist(id, "webhooks.delay", delay)?;
        prob(id, "webhooks.duplicate_prob", *duplicate_prob)?;
        prob(id, "webhooks.late_auth_prob", *late_auth_prob)?;
        dist(id, "webhooks.late_auth_delay", late_auth_delay)?;
    }
    Ok(())
}

fn broker(id: &str, b: &Broker) -> Result<(), String> {
    match *b {
        Broker::Kafka {
            partitions,
            rebalance_ms,
            ..
        } => {
            positive(id, "broker.partitions", partitions)?;
            cap(id, "broker.partitions", partitions, MAX_PARTITIONS)?;
            positive(id, "broker.rebalance_ms", rebalance_ms)
        }
        Broker::Rabbitmq {
            prefetch,
            delivery_limit,
            ..
        } => {
            positive(id, "broker.prefetch", prefetch)?;
            positive(id, "broker.delivery_limit", delivery_limit)
        }
        Broker::Nats {
            ack_wait_ms,
            max_deliver,
            max_ack_pending,
        } => {
            positive(id, "broker.ack_wait_ms", ack_wait_ms)?;
            positive(id, "broker.max_deliver", max_deliver)?;
            positive(id, "broker.max_ack_pending", max_ack_pending)
        }
        Broker::RedisStreams {
            autoclaim_idle_ms,
            autoclaim_interval_ms,
        } => {
            positive(id, "broker.autoclaim_idle_ms", autoclaim_idle_ms)?;
            positive(id, "broker.autoclaim_interval_ms", autoclaim_interval_ms)
        }
        Broker::Sqs {
            visibility_timeout_ms,
            max_receive_count,
            ..
        } => {
            positive(id, "broker.visibility_timeout_ms", visibility_timeout_ms)?;
            positive(id, "broker.max_receive_count", max_receive_count)
        }
    }
}

fn worker(id: &str, c: &WorkerConfig) -> Result<(), String> {
    positive(id, "replicas", c.replicas)?;
    positive(id, "concurrency", c.concurrency)?;
    positive(id, "pool_size", c.pool_size)?;
    dist(id, "process_time", &c.process_time)?;
    positive(id, "db_timeout_ms", c.db_timeout_ms)?;
    retry(id, "retry", &c.retry)?;
    prob(id, "crash_prob", c.crash_prob)?;
    positive(id, "restart_ms", c.restart_ms)?;
    prob(id, "poison_prob", c.poison_prob)?;
    retry(id, "payment_retry", &c.payment_retry)?;
    if u64::from(c.replicas) * u64::from(c.concurrency) > MAX_WORKER_SLOTS {
        return Err(format!(
            "{id}: replicas × concurrency must be ≤ {MAX_WORKER_SLOTS}"
        ));
    }
    Ok(())
}

/// Every value rule for one box, in field order.
pub(crate) fn check_box(id: &str, config: &BoxConfig) -> Result<(), String> {
    match config {
        BoxConfig::Buyers {} => Ok(()),
        BoxConfig::LoadBalancer {
            algorithm,
            tech,
            max_conn_per_backend,
        } => {
            let (alg_ok, cap_ok) = crate::capabilities::lb_supports(*tech, *algorithm);
            fn name(v: &impl serde::Serialize) -> String {
                serde_json::to_value(v)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .unwrap_or_default()
            }
            if !alg_ok {
                return Err(format!(
                    "{id}: algorithm {} not supported by load_balancer tech {}",
                    name(algorithm),
                    name(tech)
                ));
            }
            match max_conn_per_backend {
                Some(0) => Err(format!("{id}: max_conn_per_backend must be > 0")),
                Some(_) if !cap_ok => Err(format!(
                    "{id}: max_conn_per_backend not supported by load_balancer tech {}",
                    name(tech)
                )),
                _ => Ok(()),
            }
        }
        BoxConfig::Checkout(c) => checkout(id, c),
        BoxConfig::Payment(c) => payment(id, c),
        BoxConfig::Postgres(c) => {
            positive(id, "max_connections", c.max_connections)?;
            positive(id, "cpu_cores", c.cpu_cores)?;
            dist(id, "stmt_time", &c.stmt_time)?;
            dist(id, "commit_time", &c.commit_time)?;
            strategy(id, &c.strategy)?;
            replication(id, &c.replication)
        }
        BoxConfig::Mysql(c) => {
            positive(id, "max_connections", c.max_connections)?;
            positive(id, "cpu_cores", c.cpu_cores)?;
            dist(id, "stmt_time", &c.stmt_time)?;
            dist(id, "commit_time", &c.commit_time)?;
            strategy(id, &c.strategy)?;
            positive(id, "lock_wait_timeout_ms", c.lock_wait_timeout_ms)?;
            replication(id, &c.replication)
        }
        BoxConfig::DistributedSql(c) => {
            match &c.flavor {
                DsqlFlavor::Tidb { tso_time } => dist(id, "flavor.tso_time", tso_time)?,
                DsqlFlavor::Spanner { commit_wait } => {
                    dist(id, "flavor.commit_wait", commit_wait)?;
                }
                _ => {}
            }
            positive(id, "max_connections", c.max_connections)?;
            positive(id, "nodes", c.nodes)?;
            cap(id, "nodes", c.nodes, MAX_NODES)?;
            positive(id, "cores_per_node", c.cores_per_node)?;
            dist(id, "stmt_time", &c.stmt_time)?;
            dist(id, "commit_time", &c.commit_time)?;
            dist(id, "raft_rtt", &c.raft_rtt)?;
            strategy(id, &c.strategy)
        }
        BoxConfig::Nosql(c) => {
            match &c.flavor {
                NosqlFlavor::Dynamodb { item_wcu } => positive(id, "flavor.item_wcu", *item_wcu)?,
                NosqlFlavor::CassandraLwt {
                    rounds,
                    rtt,
                    cas_timeout_ms,
                } => {
                    positive(id, "flavor.rounds", *rounds)?;
                    dist(id, "flavor.rtt", rtt)?;
                    positive(id, "flavor.cas_timeout_ms", *cas_timeout_ms)?;
                }
                NosqlFlavor::AerospikeAp {} => {}
            }
            dist(id, "op_time", &c.op_time)?;
            strategy(id, &c.strategy)
        }
        BoxConfig::ConnectionPooler(c) => {
            positive(id, "pool_size", c.pool_size)?;
            positive(id, "max_client_conn", c.max_client_conn)?;
            prob(id, "pin_prob", c.pin_prob)?;
            if c.flavor == PoolerFlavor::Pgbouncer && c.pin_prob != 0.0 {
                return Err(format!("{id}: pgbouncer requires pin_prob 0"));
            }
            Ok(())
        }
        BoxConfig::CacheKv(c) => {
            dist(id, "cmd_time", &c.cmd_time)?;
            dist(id, "script_time", &c.script_time)?;
            strategy(id, &c.strategy)?;
            replication(id, &c.replication)
        }
        BoxConfig::QueueStream(c) => {
            if c.tech == QueueTech::Redpanda && !matches!(c.broker, Broker::Kafka { .. }) {
                return Err(format!("{id}: tech redpanda needs a kafka broker"));
            }
            broker(id, &c.broker)?;
            dist(id, "publish_time", &c.publish_time)?;
            dist(id, "deliver_time", &c.deliver_time)
        }
        BoxConfig::Worker(c) => worker(id, c),
        BoxConfig::OutboxRelay(c) => {
            match &c.mode {
                OutboxMode::Polling { interval_ms, batch } => {
                    positive(id, "mode.interval_ms", *interval_ms)?;
                    positive(id, "mode.batch", *batch)?;
                }
                OutboxMode::Cdc { lag } => dist(id, "mode.lag", lag)?,
            }
            prob(id, "crash_prob", c.crash_prob)?;
            positive(id, "restart_ms", c.restart_ms)
        }
        BoxConfig::Reconciler(c) => {
            positive(id, "interval_ms", c.interval_ms)?;
            positive(id, "settle_after_ms", c.settle_after_ms)
        }
        BoxConfig::OrderSaga(c) => {
            retry(id, "retry", &c.retry)?;
            if let Some(n) = c.slots {
                positive(id, "slots", n)?;
            }
            if matches!(
                c.retry.backoff,
                Backoff::FullJitter { .. } | Backoff::DecorrelatedJitter { .. }
            ) {
                return Err(format!(
                    "{id}: retry.backoff must be none, fixed or exponential (Temporal has no jitter)"
                ));
            }
            Ok(())
        }
        BoxConfig::ReservationExpiry(c) => {
            positive(id, "interval_ms", c.interval_ms)?;
            positive(id, "batch", c.batch)
        }
        BoxConfig::Cluster(_)
        | BoxConfig::Deployment(_)
        | BoxConfig::Autoscaler(_)
        | BoxConfig::HealthProbes(_)
        | BoxConfig::Gateway(_)
        | BoxConfig::ServiceMesh(_)
        | BoxConfig::Chaos(_)
        | BoxConfig::Bots {} => Ok(()),
        BoxConfig::Cdn(c) => {
            dist(id, "edge_time", &c.edge_time)?;
            if c.cacheable {
                positive(id, "ttl_ms", c.ttl_ms)?;
            }
            dist(id, "origin_time", &c.origin_time)?;
            positive(id, "origin_concurrency", c.origin_concurrency)
        }
        BoxConfig::BotFilter(c) => {
            dist(id, "inspect_time", &c.inspect_time)?;
            prob(id, "detect_prob", c.detect_prob)?;
            prob(id, "false_positive_prob", c.false_positive_prob)?;
            match &c.action {
                FilterAction::Deny {} => Ok(()),
                FilterAction::Challenge {
                    abandon_prob,
                    solve_time,
                } => {
                    prob(id, "action.abandon_prob", *abandon_prob)?;
                    dist(id, "action.solve_time", solve_time)
                }
                FilterAction::Tarpit { delay_ms } => positive(id, "delay_ms", *delay_ms),
            }
        }
        BoxConfig::RateLimiter(c) => {
            range(id, "rate_per_s", c.rate_per_s, 1, 1_000_000)?;
            if matches!(
                c.algorithm,
                RateAlgorithm::FixedWindow | RateAlgorithm::SlidingWindow
            ) && u64::from(c.rate_per_s) * u64::from(c.window_ms) < 1000
            {
                return Err(format!(
                    "{id}: window holds no request (rate_per_s × window_ms < 1000)"
                ));
            }
            if let RateScope::PerInstance { instances } = c.scope {
                range(id, "instances", instances, 1, 1024)?;
            }
            dist(id, "backend_rtt", &c.backend_rtt)?;
            if let Some(ms) = c.retry_after_ms {
                positive(id, "retry_after_ms", ms)?;
            }
            Ok(())
        }
        BoxConfig::WaitingRoom(c) => {
            range(id, "outflow_per_s", c.outflow_per_s, 1, 1_000_000)?;
            if let Some(m) = c.max_active {
                positive(id, "max_active", m)?;
            }
            positive(id, "session_ms", c.session_ms)?;
            if c.poll_ms < 100 {
                return Err(format!("{id}: poll_ms must be ≥ 100"));
            }
            range(id, "datacenters", c.datacenters, 1, 64)?;
            positive(id, "sync_ms", c.sync_ms)
        }
        BoxConfig::Lottery(c) => {
            positive(id, "entry_window_ms", c.entry_window_ms)?;
            positive(id, "tokens", c.tokens)?;
            positive(id, "token_ttl_ms", c.token_ttl_ms)?;
            dist(id, "notify", &c.notify)
        }
    }
}
