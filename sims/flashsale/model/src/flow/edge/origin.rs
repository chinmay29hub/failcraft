//! Origin fetch slots for uncollapsed misses and serialized hit-for-miss bypass.

use std::collections::BTreeMap;

use failcraft_engine_core::Metrics;
use failcraft_engine_flow::series::{Carry, Chunk, Fifo};
use failcraft_schema::CdnConfig;

use super::super::client::Sends;
use super::Cdn;
use crate::edge::cdn::Page;
use crate::flow::server::add_counter;
use crate::metrics::CdnHandles;

pub(super) struct Origin {
    serial: bool,
    capacity: f64,
    busy: f64,
    waiting: f64,
    queue: Fifo<2>,
    requests: BTreeMap<u32, Sends>,
    scratch: Vec<Chunk<2>>,
    done: BTreeMap<usize, Fetches>,
    fetches: Carry,
}

#[derive(Default)]
struct Fetches {
    mass: f64,
    requests: Sends,
}

impl Origin {
    pub(super) fn new(cfg: &CdnConfig) -> Self {
        // Uncacheable collapsing serves joined requests one fetch at a time.
        let serial = !cfg.cacheable && cfg.collapsing && !cfg.hit_for_miss;
        Self {
            serial,
            capacity: if serial {
                1.0
            } else {
                f64::from(cfg.origin_concurrency)
            },
            busy: 0.0,
            waiting: 0.0,
            queue: Fifo::default(),
            requests: BTreeMap::new(),
            scratch: Vec::new(),
            done: BTreeMap::new(),
            fetches: Carry::default(),
        }
    }

    pub(super) fn serial(&self) -> bool {
        self.serial
    }

    pub(super) fn state_bits(&self, bits: &mut Vec<u64>) {
        bits.extend([
            self.busy.to_bits(),
            self.waiting.to_bits(),
            self.fetches.total().to_bits(),
        ]);
    }

    /// Keep foreground request state until its fetch starts.
    pub(super) fn enqueue(
        &mut self,
        k: usize,
        requests: Sends,
        background: f64,
        m: &mut Metrics,
        h: CdnHandles,
    ) {
        let foreground = requests.full[0];
        let mass = foreground + background;
        self.waiting += mass;
        self.queue.push(k as u32, [foreground, background]);
        if foreground > 0.0 {
            self.requests.entry(k as u32).or_default().merge(requests);
        }
        if !self.serial {
            add_counter(m, h.origin_fetches, &mut self.fetches, mass);
        }
    }

    pub(super) fn complete(
        &mut self,
        k: usize,
        page: &mut Page,
        cfg: &CdnConfig,
        now_ns: u64,
    ) -> Sends {
        let Fetches {
            mass: completed,
            requests,
        } = self.done.remove(&k).unwrap_or_default();
        if completed > 0.0 {
            self.busy = (self.busy - completed).max(0.0);
            page.on_fetched(cfg, now_ns);
            if self.serial && self.waiting > 0.0 {
                page.leader = Some(0);
            }
        }
        requests
    }

    pub(super) fn start(
        &mut self,
        k: usize,
        delay: usize,
        dt_s: f64,
        m: &mut Metrics,
        h: CdnHandles,
    ) {
        let free = (self.capacity - self.busy).max(0.0);
        if self.waiting > 0.0 && free > 0.0 {
            self.scratch.clear();
            self.queue.pop_into(free, &mut self.scratch);
            let mut launched = 0.0;
            let due = self.done.entry(k.saturating_add(delay)).or_default();
            for chunk in &self.scratch {
                let [started, background] = chunk.mass;
                launched += started + background;
                if started <= 0.0 {
                    continue;
                }
                let waiting = self
                    .queue
                    .cohort_mut(chunk.tick)
                    .map_or(0.0, |rest| rest.mass[0]);
                let mut requests = if waiting <= 0.0 {
                    self.requests
                        .remove(&chunk.tick)
                        .expect("foreground fetch has requests")
                } else {
                    let cohort = self
                        .requests
                        .get_mut(&chunk.tick)
                        .expect("foreground fetch has requests");
                    let share = started / (started + waiting);
                    let requests = cohort.scaled(share, 0.0);
                    *cohort = cohort.scaled_from(share, 1.0 - share, 0.0, 0.0);
                    requests
                };
                let held = k.saturating_add(delay) - chunk.tick as usize;
                Cdn::finish_hold(&mut requests, held as f64 * dt_s);
                due.requests.merge(requests);
            }
            self.waiting = (self.waiting - launched).max(0.0);
            self.busy += launched;
            if self.serial {
                add_counter(m, h.origin_fetches, &mut self.fetches, launched);
            }
            due.mass += launched;
        }
        m.set_gauge(h.queue_depth, if self.serial { 0.0 } else { self.waiting });
    }
}
