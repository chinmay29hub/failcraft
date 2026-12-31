use failcraft_engine_core::{SampleNs, unit_f64};
use failcraft_schema::{BotFilterConfig, BotsSpec, Dist, FilterAction, Seed};

use crate::edge::EdgeStep;
use crate::entities::Outcome;
use crate::model::MS;
use crate::traffic::{TAG_SCREEN, trait_rng};

pub(crate) struct Traits {
    pub screen_u: f64,
    pub act_u: f64,
    pub solve_ns: u64,
}

pub(crate) fn traits(seed: Seed, identity: u32, solve_time: Option<&Dist>) -> Traits {
    let mut rng = trait_rng(seed, identity, TAG_SCREEN);
    let screen_u = unit_f64(&mut rng);
    let act_u = unit_f64(&mut rng);
    let solve_ns = solve_time.map_or(0, |d| d.sample_ns(&mut rng));
    Traits {
        screen_u,
        act_u,
        solve_ns,
    }
}

pub(crate) const FILTER_PASS: usize = 0;
pub(crate) const FILTER_DENY: usize = 1;
pub(crate) const FILTER_CHALLENGE: usize = 2;
pub(crate) const FILTER_TARPIT: usize = 3;

pub(crate) struct FilterDecision {
    pub step: EdgeStep,
    pub outcome_ix: usize,
    pub blocked: bool,
    pub abandoned: bool,
}

pub(crate) struct Filter {
    cleared: Vec<bool>,
}

impl Filter {
    pub fn new(identities: usize) -> Filter {
        Filter {
            cleared: vec![false; identities],
        }
    }

    pub fn decide(
        &mut self,
        cfg: &BotFilterConfig,
        bots: Option<&BotsSpec>,
        identity: u32,
        is_bot: bool,
        t: &Traits,
        inspect_ns: u64,
    ) -> FilterDecision {
        let id = identity as usize;
        if self.cleared[id] {
            return FilterDecision {
                step: EdgeStep::Pass {
                    after_ns: inspect_ns,
                },
                outcome_ix: FILTER_PASS,
                blocked: false,
                abandoned: false,
            };
        }
        let threshold = if is_bot {
            cfg.detect_prob
        } else {
            cfg.false_positive_prob
        };
        if t.screen_u >= threshold {
            return FilterDecision {
                step: EdgeStep::Pass {
                    after_ns: inspect_ns,
                },
                outcome_ix: FILTER_PASS,
                blocked: false,
                abandoned: false,
            };
        }
        match &cfg.action {
            FilterAction::Deny {} => FilterDecision {
                step: EdgeStep::Reject(Outcome::Blocked, inspect_ns),
                outcome_ix: FILTER_DENY,
                blocked: true,
                abandoned: false,
            },
            FilterAction::Tarpit { delay_ms } => FilterDecision {
                step: EdgeStep::Pass {
                    after_ns: inspect_ns + u64::from(*delay_ms) * MS,
                },
                outcome_ix: FILTER_TARPIT,
                blocked: false,
                abandoned: false,
            },
            FilterAction::Challenge { abandon_prob, .. } => {
                let passed = if is_bot {
                    t.act_u < bots.map_or(0.0, |b| b.solve_prob)
                } else {
                    t.act_u >= *abandon_prob
                };
                if passed {
                    self.cleared[id] = true;
                    let extra = if is_bot { 0 } else { t.solve_ns };
                    FilterDecision {
                        step: EdgeStep::Pass {
                            after_ns: inspect_ns + extra,
                        },
                        outcome_ix: FILTER_CHALLENGE,
                        blocked: false,
                        abandoned: false,
                    }
                } else {
                    FilterDecision {
                        step: EdgeStep::Reject(Outcome::Blocked, inspect_ns),
                        outcome_ix: FILTER_CHALLENGE,
                        blocked: true,
                        abandoned: !is_bot,
                    }
                }
            }
        }
    }

    #[cfg(test)]
    pub fn visit(
        &mut self,
        cfg: &BotFilterConfig,
        bots: Option<&BotsSpec>,
        identity: u32,
        is_bot: bool,
        t: &Traits,
        inspect_ns: u64,
    ) -> EdgeStep {
        self.decide(cfg, bots, identity, is_bot, t, inspect_ns).step
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use failcraft_schema::FilterAction;

    #[test]
    fn cleared_identity_is_not_rechallenged() {
        let cfg = BotFilterConfig {
            inspect_time: Dist::Constant { ns: 5_000_000 },
            detect_prob: 0.9,
            false_positive_prob: 1.0,
            action: FilterAction::Challenge {
                abandon_prob: 0.0,
                solve_time: Dist::Constant { ns: 200_000_000 },
            },
            tech: Default::default(),
        };
        let mut f = Filter::new(1);
        let t = Traits {
            screen_u: 0.0,
            act_u: 0.5,
            solve_ns: 200_000_000,
        };
        assert!(matches!(
            f.visit(&cfg, None, 0, false, &t, 5_000_000),
            EdgeStep::Pass {
                after_ns: 205_000_000
            }
        ));
        assert!(matches!(
            f.visit(&cfg, None, 0, false, &t, 5_000_000),
            EdgeStep::Pass {
                after_ns: 5_000_000
            }
        ));
    }
}
