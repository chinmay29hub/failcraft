//! Real-mode support: the wire buyer schedule (P6a).

use std::collections::{BTreeMap, HashMap};

use failcraft_engine_core::{RngStreams, SampleNs, TraceHasher, splitmix64};
use failcraft_schema::{
    BoxConfig, BoxId, BucketSnapshot, BuyerPlan, BuyerSchedule, DomainEvent, DomainEventKind,
    FlashSaleParams, FlashSaleSummary, HistSummary, OrderRow, OrderStatus, Outcome, PaymentStatus,
    RealRunInput, Role, RunSummary, Seed, SkuOutcome,
};
use hdrhistogram::Histogram;

use crate::checks::{self, CheckFacts, OrderFacts, OrderState, SkuFacts, Undersold};
use crate::{SIM_ID, bot_schedule, buyer_schedule, parse_and_validate};

/// PD1's schedule on the wire, cut at the run end as the model is (events at `t >= end_ns`
/// never fire). Human draws and ranks use the existing buyer schedule.
pub fn schedule(params: &FlashSaleParams, seed: Seed, end_ns: u64) -> BuyerSchedule {
    let sc = &params.scenario;
    // validation guarantees at least one sku; P2a buys skus[0] only
    let sku = sc.skus[0].id.as_str();
    let mut plans: Vec<BuyerPlan> = buyer_schedule(sc, seed)
        .into_iter()
        .filter(|p| p.send_ns < end_ns)
        .map(|p| BuyerPlan {
            buyer: p.buyer,
            rank: p.rank,
            sku: sku.to_owned(),
            arrive_ns: p.arrive_ns,
            send_ns: p.send_ns,
            key: format!("b{}-i0", p.buyer),
            double_click_ns: p
                .double_click
                .then(|| p.send_ns.saturating_add(p.double_click_delay_ns))
                .filter(|&t| t < end_ns),
            retry_backoff_ns: p.retry_backoff_ns,
            bot: false,
            bot_score: 0,
            direct: false,
            patience_ns: sc.buyers.patience_ms.map(|ms| u64::from(ms) * 1_000_000),
        })
        .collect();
    append_bot_plans(params, seed, end_ns, sku, &mut plans);
    plans.sort_unstable_by_key(|p| (p.send_ns, p.buyer));
    BuyerSchedule {
        timeout_ns: u64::from(sc.buyers.timeout_ms) * 1_000_000,
        plans,
    }
}

fn append_bot_plans(
    params: &FlashSaleParams,
    seed: Seed,
    end_ns: u64,
    sku: &str,
    plans: &mut Vec<BuyerPlan>,
) {
    let sc = &params.scenario;
    let Some(cfg) = &sc.bots else { return };
    let design = &params.design;
    let first_hop = |source: fn(&BoxConfig) -> bool| {
        let actor = design.boxes.iter().find(|b| source(&b.config))?;
        design
            .links
            .iter()
            .find(|l| l.from == actor.id && l.role == Role::Http)
            .map(|l| &l.to)
    };
    let direct = first_hop(|b| matches!(b, BoxConfig::Bots {})).is_some_and(|hop| {
        Some(hop) != first_hop(|b| matches!(b, BoxConfig::Buyers {}))
            && design.boxes.iter().any(|b| {
                &b.id == hop
                    && matches!(
                        &b.config,
                        BoxConfig::Checkout(_) | BoxConfig::LoadBalancer { .. }
                    )
            })
    });
    let streams = RngStreams::new(seed.0);
    for bot in bot_schedule(sc, seed) {
        let mut rng = streams.stream(&format!("bot/{}", bot.bot));
        let mut send_ns = bot.arrive_ns;
        let first = sc.buyers.count + bot.bot * cfg.accounts_per_bot;
        for buyer in first..first + cfg.accounts_per_bot {
            if send_ns >= end_ns {
                break;
            }
            let retry_backoff_ns = (1..cfg.attempts_per_account)
                .map(|_| cfg.gap.sample_ns(&mut rng))
                .collect();
            plans.push(BuyerPlan {
                buyer,
                rank: u32::MAX,
                sku: sku.to_owned(),
                arrive_ns: bot.arrive_ns,
                send_ns,
                key: format!("b{buyer}-i0"),
                double_click_ns: None,
                retry_backoff_ns,
                bot: true,
                bot_score: 100,
                direct,
                patience_ns: None,
            });
            send_ns = send_ns.saturating_add(cfg.gap.sample_ns(&mut rng));
        }
    }
}

/// Judges a real run: the database and payment records become `CheckFacts`, so the same
/// `checks::evaluate` as the model decides. Undersold is the labelled estimate (spec §7.5).
pub fn real_summary(input: &RealRunInput, engine_version: &str) -> Result<RunSummary, String> {
    let req = &input.request;
    if req.sim != SIM_ID {
        return Err(format!("request.sim must be {SIM_ID:?}, got {:?}", req.sim));
    }
    let (params, topo) = parse_and_validate(req)?;
    let skus = &params.scenario.skus;
    let sku_ix: HashMap<&str, usize> = skus
        .iter()
        .enumerate()
        .map(|(i, s)| (s.id.as_str(), i))
        .collect();

    let mut orders: Vec<&OrderRow> = input.db.orders.iter().collect();
    orders.sort_by_key(|o| o.id);
    let mut sku_of = Vec::with_capacity(orders.len());
    for (i, o) in orders.iter().enumerate() {
        let Some(&k) = sku_ix.get(o.sku.as_str()) else {
            return Err(format!(
                "db.orders: order {} names unknown sku {:?}",
                o.id, o.sku
            ));
        };
        if o.qty != 1 {
            return Err(format!(
                "db.orders: order {} qty must be 1, got {}",
                o.id, o.qty
            ));
        }
        if o.id > u64::from(u32::MAX) {
            return Err(format!("db.orders: order id {} exceeds u32::MAX", o.id));
        }
        if i > 0 && orders[i - 1].id == o.id {
            return Err(format!("db.orders: duplicate order id {}", o.id));
        }
        sku_of.push(k);
    }
    let mut ledger: Vec<_> = input.ledger.iter().collect();
    ledger.sort_by_key(|e| e.req);
    if let Some(w) = ledger.windows(2).find(|w| w[0].req == w[1].req) {
        return Err(format!("ledger: duplicate req {}", w[0].req));
    }
    let rows: Vec<&failcraft_schema::SkuRow> = skus
        .iter()
        .map(|s| {
            input
                .db
                .skus
                .iter()
                .find(|r| r.id == s.id.as_str())
                .ok_or_else(|| format!("db.skus: missing row for sku {:?}", s.id.as_str()))
        })
        .collect::<Result<_, _>>()?;

    // Real mode uses one checkout. An async worker can own order creation or payment.
    let checkout = &topo.checkouts[0];
    let box_of = |ix: usize| topo.box_ids[ix].clone();
    let queue = checkout.queue.or_else(|| {
        checkout.db.and_then(|db| {
            topo.relays
                .iter()
                .find(|relay| relay.source == db)
                .map(|relay| relay.queue)
        })
    });
    let worker = queue.and_then(|q| topo.workers.iter().find(|worker| worker.queue == q));
    let db = checkout
        .db
        .or_else(|| worker.map(|worker| worker.db))
        .unwrap_or(checkout.store);
    let (checkout_box, store_box) = (box_of(checkout.box_ix), box_of(topo.stores[db].box_ix));
    let created_box = match (checkout.queue, worker) {
        (Some(_), Some(worker)) => box_of(worker.box_ix),
        _ => checkout_box,
    };
    let pay_box = checkout
        .payment
        .or_else(|| worker.and_then(|worker| worker.payment))
        .map(|p| box_of(topo.payments[p].0));
    let mut captured: Vec<_> = input
        .payments
        .iter()
        .filter(|p| p.status == PaymentStatus::Captured)
        .collect();
    captured.sort_by(|a, b| a.id.cmp(&b.id));
    if !captured.is_empty() && pay_box.is_none() {
        return Err("payments: the design has no payment box".into());
    }

    // Every candidate witness event gets an id, from 1 (ruling P6a-30): per order `order_created`,
    // `read`, `write`; then each captured payment. Only referenced ones reach the summary.
    let mut events: Vec<DomainEvent> = Vec::new();
    let mut push = |t_ns, box_id: &BoxId, buyer, attempt, kind| {
        events.push(DomainEvent {
            id: events.len() as u64 + 1,
            t_ns,
            box_id: box_id.clone(),
            buyer,
            attempt,
            kind,
        });
        events.len() as u64
    };
    let mut created: HashMap<u64, u64> = HashMap::new();
    let mut read: HashMap<u64, u64> = HashMap::new();
    let mut wrote: HashMap<u64, u64> = HashMap::new();
    for (o, &k) in orders.iter().zip(&sku_of) {
        let sku = skus[k].id.clone();
        let at = |t: Option<u64>| t.unwrap_or(o.created_ns);
        let kind = DomainEventKind::OrderCreated { order: o.id as u32 };
        created.insert(
            o.id,
            push(o.created_ns, &created_box, o.buyer, o.attempt, kind),
        );
        if let Some(value) = o.read_stock {
            let kind = DomainEventKind::Read {
                sku: sku.clone(),
                value,
            };
            read.insert(
                o.id,
                push(at(o.read_ns), &store_box, o.buyer, o.attempt, kind),
            );
        }
        if let Some(value) = o.wrote_stock {
            let kind = DomainEventKind::Write { sku, value };
            wrote.insert(
                o.id,
                push(at(o.wrote_ns), &store_box, o.buyer, o.attempt, kind),
            );
        }
    }
    let by_id: HashMap<u64, &OrderRow> = orders.iter().map(|o| (o.id, *o)).collect();
    let mut capture_ev: HashMap<u64, Vec<u64>> = HashMap::new();
    let mut orphans = Vec::new();
    for p in &captured {
        let (buyer, attempt) = by_id.get(&p.order).map_or((0, 0), |o| (o.buyer, o.attempt));
        let pay_box = pay_box.as_ref().expect("checked above");
        let ev = push(
            p.created_ns,
            pay_box,
            buyer,
            attempt,
            DomainEventKind::PaymentCaptured,
        );
        if by_id.contains_key(&p.order) {
            capture_ev.entry(p.order).or_default().push(ev);
        } else {
            orphans.push(ev);
        }
    }

    // Facts.
    let mut refunded: HashMap<u64, u32> = HashMap::new();
    for payment in &input.payments {
        if payment.status == PaymentStatus::Refunded && by_id.contains_key(&payment.order) {
            *refunded.entry(payment.order).or_default() += 1;
        }
    }
    let mut key_ix: HashMap<&str, u32> = HashMap::new();
    let mut facts_orders = Vec::with_capacity(orders.len());
    for (o, &k) in orders.iter().zip(&sku_of) {
        let next = key_ix.len() as u32;
        let key = *key_ix.entry(o.key.as_str()).or_insert(next);
        let caps = capture_ev.get(&o.id);
        let refunds = refunded.get(&o.id).copied().unwrap_or(0);
        facts_orders.push(OrderFacts {
            buyer: o.buyer,
            key,
            sku: u16::try_from(k).map_err(|_| "scenario: too many skus".to_string())?,
            status: match o.status {
                OrderStatus::Pending => OrderState::Pending,
                OrderStatus::Confirmed => OrderState::Confirmed,
                OrderStatus::Cancelled => OrderState::Cancelled,
            },
            needs_payment: pay_box.is_some(),
            created: created[&o.id],
            captures: caps.map_or(0, |c| c.len() as u32) + refunds,
            first_capture: caps.and_then(|c| c.first().copied()),
            refunds,
        });
    }
    let mut ranks = vec![0; params.scenario.buyers.count as usize];
    for p in buyer_schedule(&params.scenario, req.seed) {
        ranks[p.buyer as usize] = p.rank;
    }

    let confirmed = |k: usize| {
        orders
            .iter()
            .zip(&sku_of)
            .filter(move |&(o, &s)| s == k && o.status == OrderStatus::Confirmed)
            .map(|(o, _)| *o)
    };
    let mut lost_updates: Vec<(u64, Vec<u64>)> = Vec::new();
    for (k, sku) in skus.iter().enumerate() {
        if confirmed(k).any(|o| o.read_stock.is_some()) {
            // Confirmed orders that read v and wrote v - 1 overwrote one another.
            let mut groups: BTreeMap<i64, Vec<&OrderRow>> = BTreeMap::new();
            for o in confirmed(k) {
                if let (Some(r), Some(w)) = (o.read_stock, o.wrote_stock)
                    && r.checked_sub(1) == Some(w)
                {
                    groups.entry(r).or_default().push(o);
                }
            }
            for mut g in groups.into_values().filter(|g| g.len() > 1) {
                g.sort_by_key(|o| (o.read_ns, o.id));
                let (a, b) = (g[0], g[1]);
                lost_updates.push((
                    a.read_ns.unwrap_or(a.created_ns),
                    vec![read[&a.id], read[&b.id], wrote[&a.id], wrote[&b.id]],
                ));
            }
        } else {
            // Conditional update reads nothing: the confirmed orders beyond the stock are the lost ones.
            let mut c: Vec<_> = confirmed(k).collect();
            c.sort_by_key(|o| (o.confirmed_ns.unwrap_or(o.created_ns), o.id));
            let skip = usize::try_from(sku.stock).unwrap_or(usize::MAX);
            for o in c.into_iter().skip(skip) {
                lost_updates.push((o.confirmed_ns.unwrap_or(o.created_ns), vec![created[&o.id]]));
            }
        }
    }
    lost_updates.sort_by_key(|(t, _)| *t);

    let sold_outs = ledger
        .iter()
        .filter(|e| e.outcome == Outcome::SoldOut)
        .count() as u64;
    let unsold: u64 = skus
        .iter()
        .enumerate()
        .map(|(k, s)| s.stock.saturating_sub(confirmed(k).count() as u64))
        .sum();
    let facts = CheckFacts {
        skus: skus
            .iter()
            .map(|s| SkuFacts {
                initial: s.stock,
                per_user_limit: s.per_user_limit,
            })
            .collect(),
        orders: facts_orders,
        ranks,
        owners: Vec::new(),
        lost_updates: lost_updates.into_iter().map(|(_, w)| w).collect(),
        undersold: Undersold::Estimate(unsold.min(sold_outs)),
        orphan_captures: orphans,
    };
    let checks = checks::evaluate(&facts);

    let mut used: Vec<u64> = checks
        .iter()
        .flat_map(|c| c.witnesses.iter().flatten().copied())
        .collect();
    used.sort_unstable();
    used.dedup();
    // ids are 1-based positions in `events`
    let witness_events = used
        .iter()
        .map(|&id| events[id as usize - 1].clone())
        .collect();

    let mut latency = Histogram::<u64>::new(3).expect("3 sigfig is valid");
    // Buyers' checkout replies only, as the collector and the model count latency: no
    // waiting-room "queued" replies and no bots (numbered from buyers.count up).
    for e in ledger
        .iter()
        .filter(|e| e.outcome != Outcome::Queued && e.buyer < params.scenario.buyers.count)
    {
        latency
            .record(e.done_ns.saturating_sub(e.intended_ns))
            .expect("auto-resizing histogram records any value");
    }
    let sim_summary = FlashSaleSummary {
        checks,
        witness_events,
        skus: skus
            .iter()
            .enumerate()
            .map(|(k, s)| SkuOutcome {
                id: s.id.clone(),
                initial: s.stock,
                confirmed: confirmed(k).count() as u64,
                true_remaining: s.stock as i64
                    - orders
                        .iter()
                        .zip(&sku_of)
                        .filter(|&(o, &sk)| sk == k && o.status != OrderStatus::Cancelled)
                        .count() as i64,
                row_value: rows[k].stock,
                cache_value: rows[k].cache,
            })
            .collect(),
        latency: HistSummary {
            count: latency.len(),
            p50_ns: latency.value_at_quantile(0.50),
            p95_ns: latency.value_at_quantile(0.95),
            p99_ns: latency.value_at_quantile(0.99),
            max_ns: latency.max(),
        },
        k8s: None,
    };

    let mut h = TraceHasher::new();
    for e in &ledger {
        for v in [
            e.req,
            u64::from(e.buyer),
            e.outcome as u64,
            e.order.unwrap_or(0),
        ] {
            h.write_u64(v);
        }
    }
    let mut summary = RunSummary {
        engine_version: engine_version.to_owned(),
        sim: SIM_ID.to_owned(),
        seed: req.seed,
        end_time_ns: input.duration_ns,
        events_processed: ledger.len() as u64,
        truncated: false,
        result_hash: format!("{:016x}", h.finish() ^ splitmix64(ledger.len() as u64)),
        output_hash: String::new(),
        sim_summary: serde_json::to_value(sim_summary).expect("the summary serializes"),
    };
    summary.output_hash = output_hash(&input.buckets, &summary);
    Ok(summary)
}

/// `Engine::summary`'s `output_hash`, replicated because `Metrics::buckets_hash` is
/// crate-private (ruling P6a-31; the test `output_hash_matches_engine` pins it): FNV-1a over
/// the JSON of each bucket, then over the summary fields with sorted keys, minus the hashes.
pub fn output_hash(buckets: &[BucketSnapshot], summary: &RunSummary) -> String {
    let mut h = TraceHasher::new();
    for b in buckets {
        serde_json::to_writer(&mut h, b).expect("bucket serializes");
    }
    let fields = serde_json::json!({
        "engine_version": summary.engine_version,
        "sim": summary.sim,
        "seed": summary.seed,
        "end_time_ns": summary.end_time_ns,
        "events_processed": summary.events_processed,
        "truncated": summary.truncated,
        "sim_summary": summary.sim_summary,
    });
    serde_json::to_writer(&mut h, &fields).expect("summary fields serialize");
    format!("{:016x}", h.finish())
}
