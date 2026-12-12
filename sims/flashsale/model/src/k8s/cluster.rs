//! K3/K11: cluster node binder, node autoscaler helper, and CrashLoopBackOff.

pub(crate) const BACKOFF_RESET_NS: u64 = 600_000_000_000;
const BASE_BACKOFF_NS: u64 = 10_000_000_000;
const MAX_BACKOFF_NS: u64 = 300_000_000_000;

struct Node {
    cpu_free: u32,
    mem_free: u32,
    cached: Vec<(u16, u32)>,
}

pub(crate) struct Nodes {
    unlimited: bool,
    cpu: u32,
    mem: u32,
    nodes: Vec<Node>,
}

impl Nodes {
    pub fn new(count: u32, cpu: u32, mem: u32) -> Nodes {
        let nodes = (0..count)
            .map(|_| Node {
                cpu_free: cpu,
                mem_free: mem,
                cached: Vec::new(),
            })
            .collect();
        Nodes {
            unlimited: false,
            cpu,
            mem,
            nodes,
        }
    }

    pub fn unlimited() -> Nodes {
        Nodes {
            unlimited: true,
            cpu: 0,
            mem: 0,
            nodes: Vec::new(),
        }
    }

    pub fn bind(&mut self, cpu: u32, mem: u32) -> Option<u32> {
        if self.unlimited {
            return Some(0);
        }
        for (i, n) in self.nodes.iter_mut().enumerate() {
            if n.cpu_free >= cpu && n.mem_free >= mem {
                n.cpu_free -= cpu;
                n.mem_free -= mem;
                return Some(i as u32);
            }
        }
        None
    }

    pub fn release(&mut self, node: u32, cpu: u32, mem: u32) {
        if self.unlimited {
            return;
        }
        let n = &mut self.nodes[node as usize];
        n.cpu_free = (n.cpu_free + cpu).min(self.cpu);
        n.mem_free = (n.mem_free + mem).min(self.mem);
    }

    pub fn add_ready(&mut self) -> u32 {
        let ix = self.nodes.len() as u32;
        self.nodes.push(Node {
            cpu_free: self.cpu,
            mem_free: self.mem,
            cached: Vec::new(),
        });
        ix
    }

    pub fn cached(&self, node: u32, dep: u16, rev: u32) -> bool {
        if self.unlimited {
            return false;
        }
        self.nodes[node as usize].cached.contains(&(dep, rev))
    }

    pub fn mark_cached(&mut self, node: u32, dep: u16, rev: u32) {
        if self.unlimited {
            return;
        }
        let c = &mut self.nodes[node as usize].cached;
        if !c.contains(&(dep, rev)) {
            c.push((dep, rev));
        }
    }
}

pub(crate) fn nodes_needed(
    pending_cpu: u64,
    pending_mem: u64,
    node_cpu: u32,
    node_mem: u32,
    ready: u32,
    provisioning: u32,
    max_nodes: u32,
) -> u32 {
    let by_cpu = if node_cpu > 0 {
        pending_cpu.div_ceil(u64::from(node_cpu))
    } else {
        0
    };
    let by_mem = if node_mem > 0 {
        pending_mem.div_ceil(u64::from(node_mem))
    } else {
        0
    };
    let rem = by_cpu.max(by_mem).saturating_sub(u64::from(provisioning));
    let cap = u64::from(max_nodes).saturating_sub(u64::from(ready) + u64::from(provisioning));
    rem.min(cap) as u32
}

pub(crate) fn backoff_delay_ns(restart_no: u32) -> u64 {
    let shift = restart_no.saturating_sub(1).min(5);
    (BASE_BACKOFF_NS << shift).min(MAX_BACKOFF_NS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_fit_and_pending() {
        let mut n = Nodes::new(2, 1000, 1024);
        assert_eq!(
            [n.bind(600, 1), n.bind(600, 1), n.bind(600, 1)],
            [Some(0), Some(1), None]
        );
        n.release(0, 600, 1);
        assert_eq!(n.bind(600, 1), Some(0));
    }

    #[test]
    fn unlimited_never_pends() {
        let mut n = Nodes::unlimited();
        for _ in 0..1000 {
            assert!(n.bind(u32::MAX / 2, 1).is_some());
        }
    }

    #[test]
    fn node_autoscaler_respects_cap_and_inflight() {
        assert_eq!(nodes_needed(2500, 0, 1000, 1024, 2, 0, 10), 3);
        assert_eq!(nodes_needed(2500, 0, 1000, 1024, 2, 1, 10), 2);
        assert_eq!(nodes_needed(2500, 0, 1000, 1024, 9, 0, 10), 1);
        assert_eq!(nodes_needed(0, 4096, 1000, 1024, 1, 0, 10), 4);
    }

    #[test]
    fn crashloop_backoff_sequence() {
        let s = 1_000_000_000;
        assert_eq!(
            (1..=7).map(backoff_delay_ns).collect::<Vec<_>>(),
            [10 * s, 20 * s, 40 * s, 80 * s, 160 * s, 300 * s, 300 * s]
        );
    }
}
