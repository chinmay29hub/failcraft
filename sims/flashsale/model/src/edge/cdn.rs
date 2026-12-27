use failcraft_schema::{CdnConfig, Swr};

use crate::model::MS;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Get {
    Hit,
    Stale { revalidate: bool },
    Join,
    Fetch,
}

pub(crate) struct Page {
    pub expires_ns: u64,
    pub stale_until_ns: u64,
    pub has_copy: bool,
    pub leader: Option<u32>,
}

impl Page {
    pub fn new() -> Self {
        Page {
            expires_ns: 0,
            stale_until_ns: 0,
            has_copy: false,
            leader: None,
        }
    }

    pub fn on_get(&mut self, cfg: &CdnConfig, now_ns: u64) -> Get {
        if !cfg.cacheable {
            if cfg.collapsing && !cfg.hit_for_miss && self.leader.is_some() {
                return Get::Join;
            }
            return Get::Fetch;
        }
        if self.has_copy && now_ns < self.expires_ns {
            return Get::Hit;
        }
        if self.has_copy && now_ns < self.stale_until_ns {
            match cfg.swr {
                Swr::None => {}
                Swr::Async => {
                    return Get::Stale {
                        revalidate: self.leader.is_none(),
                    };
                }
                Swr::Naive => {
                    return if self.leader.is_none() {
                        Get::Fetch
                    } else {
                        Get::Stale { revalidate: false }
                    };
                }
            }
        }
        if cfg.collapsing && self.leader.is_some() {
            Get::Join
        } else {
            Get::Fetch
        }
    }

    pub fn on_fetched(&mut self, cfg: &CdnConfig, now_ns: u64) {
        self.leader = None;
        if cfg.cacheable {
            self.has_copy = true;
            self.expires_ns = now_ns.saturating_add(u64::from(cfg.ttl_ms) * MS);
            self.stale_until_ns = self.expires_ns.saturating_add(u64::from(cfg.stale_ms) * MS);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use failcraft_schema::{Dist, Swr};

    const MS: u64 = 1_000_000;

    fn cfg(
        ttl_ms: u32,
        stale_ms: u32,
        swr: Swr,
        collapsing: bool,
        cacheable: bool,
        hit_for_miss: bool,
    ) -> CdnConfig {
        CdnConfig {
            edge_time: Dist::Constant { ns: 2 * MS },
            ttl_ms,
            stale_ms,
            swr,
            collapsing,
            cacheable,
            hit_for_miss,
            origin_time: Dist::Constant { ns: 50 * MS },
            origin_concurrency: 4,
            tech: Default::default(),
        }
    }

    #[test]
    fn fresh_hit_then_expiry_miss() {
        let c = cfg(500, 0, Swr::None, true, true, false);
        let mut p = Page::new();
        assert_eq!(p.on_get(&c, 0), Get::Fetch);
        p.on_fetched(&c, 50 * MS);
        assert_eq!(p.on_get(&c, 100 * MS), Get::Hit);
        assert_eq!(p.on_get(&c, 550 * MS), Get::Fetch);
    }

    #[test]
    fn collapsing_joins_inflight_fetch() {
        let c = cfg(500, 0, Swr::None, true, true, false);
        let mut p = Page::new();
        assert_eq!(p.on_get(&c, 0), Get::Fetch);
        p.leader = Some(0);
        assert_eq!(p.on_get(&c, 10 * MS), Get::Join);
    }

    #[test]
    fn async_swr_serves_stale_and_revalidates_once() {
        let c = cfg(500, 1000, Swr::Async, true, true, false);
        let mut p = Page::new();
        p.on_fetched(&c, 0);
        assert_eq!(p.on_get(&c, 600 * MS), Get::Stale { revalidate: true });
        p.leader = Some(1);
        assert_eq!(p.on_get(&c, 610 * MS), Get::Stale { revalidate: false });
    }

    #[test]
    fn naive_swr_first_fetches_others_stale() {
        let c = cfg(500, 1000, Swr::Naive, true, true, false);
        let mut p = Page::new();
        p.on_fetched(&c, 0);
        assert_eq!(p.on_get(&c, 600 * MS), Get::Fetch);
        p.leader = Some(1);
        assert_eq!(p.on_get(&c, 610 * MS), Get::Stale { revalidate: false });
    }

    #[test]
    fn uncacheable_with_collapsing_serializes() {
        let c = cfg(500, 0, Swr::None, true, false, false);
        let mut p = Page::new();
        assert_eq!(p.on_get(&c, 0), Get::Fetch);
        p.leader = Some(0);
        assert_eq!(p.on_get(&c, 10 * MS), Get::Join);
        p.on_fetched(&c, 50 * MS);
        assert!(!p.has_copy);
    }
}
