//! Scarcity experiment: does resource depletion change *learned
//! behaviour*, not just survival outcome? Master acceptance criterion:
//! "resource depletion changes learned behaviour."
//!
//! Scoped like the C4/C8 experiments: one region, no migration, no
//! reproduction (not needed for this question — it's about individual
//! foraging *behaviour*, not population dynamics). Real geography/
//! ecology/biology/senses/motor/brain-tabular throughout; only
//! `ecology::ForagingConfig` differs between the two conditions.
//!
//! Behavioural metrics, not just survival: mean ticks until an
//! individual's first successful `Ingest`, and mean tiles moved per
//! tick (search effort/exploration) — if scarcity changes behaviour,
//! these should differ even if overall survival doesn't.

use biology::{
    apply_metabolic_consequences, calculate_reward, generate_founders, BiologicalDelta,
    BiologicalState, MetabolicConfig, RewardWeights, Traits,
};
use brain_api::{Brain, Experience};
use ecology::{ForageSignal, ForagingConfig, ForagingGrid};
use geography::{generate_region, RegionMap, REGION_SIZE};
use identifiers::RegionId;
use motor::{evaluate_action, ActionIntent, ActionKind, LocalPosition};
use senses::Observation;

const FOOD_SENSING_RANGE: u32 = 12;
const ENERGY_RESTORED_PER_UNIT_FOOD: f32 = 0.05;
const METABOLIC_HUNGER_PER_TICK: f32 = 0.002;
const METABOLIC_ENERGY_PER_TICK: f32 = 0.001;

/// Food is common and regenerates quickly — searching should be easy.
pub fn abundant_config() -> ForagingConfig {
    ForagingConfig {
        placement_probability: 0.20,
        patch_capacity: 20.0,
        patch_regeneration_rate: 0.08,
    }
}

/// Food is rare and regenerates slowly — searching should be hard.
/// Deliberately not zero: a condition with no food at all isn't a
/// "scarcity" comparison, it's a "nobody can survive" comparison,
/// which would tell us nothing about *behaviour*.
pub fn scarce_config() -> ForagingConfig {
    ForagingConfig {
        placement_probability: 0.02,
        patch_capacity: 20.0,
        patch_regeneration_rate: 0.02,
    }
}

struct Individual {
    position: LocalPosition,
    biology: BiologicalState,
    traits: Traits,
    brain: Box<dyn Brain>,
    pending: Option<(Observation, ActionIntent, f32)>,
    ticks_to_first_ingest: Option<u32>,
    tiles_moved: u32,
}

/// Per-run behavioural metrics — this experiment's whole point, not a
/// secondary note on top of survival.
#[derive(Debug, Clone, Copy)]
pub struct BehaviorMetrics {
    pub population: u32,
    /// Individuals who never successfully ate during the run are
    /// excluded from this mean (there is nothing to average), not
    /// counted as zero — see `mean_ticks_to_first_ingest`'s doc.
    pub individuals_who_ever_ate: u32,
    pub mean_ticks_to_first_ingest: Option<f64>,
    pub mean_tiles_moved_per_tick: f64,
    pub survival_rate: f64,
}

fn sense(biology: &BiologicalState, forage_signal: Option<ForageSignal>) -> Observation {
    let mut internal = [0.0; senses::INTERNAL_LEN];
    internal[0] = biology.health();
    internal[1] = biology.hunger();
    internal[2] = biology.thirst();
    internal[3] = biology.energy();
    let mut visual = [0.0; senses::VISUAL_LEN];
    if let Some(signal) = forage_signal {
        visual[0] = signal.direction_x;
        visual[1] = signal.direction_y;
        visual[2] = signal.distance_fraction;
        visual[3] = signal.abundance_fraction;
    }
    Observation::new(
        internal,
        visual,
        [0.0; senses::AUDITORY_LEN],
        [0.0; senses::TACTILE_LEN],
        [0.0; senses::SMELL_LEN],
    )
}

fn first_passable_tile(region: &RegionMap) -> LocalPosition {
    for y in 0..REGION_SIZE {
        for x in 0..REGION_SIZE {
            if region.tile_at(x, y).terrain.is_passable() {
                return LocalPosition { x, y };
            }
        }
    }
    panic!("a generated region must contain at least one passable tile");
}

/// Runs one (seed, foraging condition) population and measures
/// behaviour, not just outcome. `founders_per_region` individuals, one
/// region, `ticks` ticks, tabular SARSA only (the only architecture
/// with a real learned policy to adapt its search behaviour with).
pub fn run_and_measure(
    seed: u64,
    config: &ForagingConfig,
    ticks: u32,
    population: u32,
) -> BehaviorMetrics {
    let region_id = RegionId::new(0);
    let map = generate_region(seed, region_id);
    let mut food = ForagingGrid::generate(&map, config, seed);
    let start = first_passable_tile(&map);
    let metabolic_config = MetabolicConfig::default();

    let founders = generate_founders(seed, region_id, population);
    let mut individuals: Vec<Individual> = founders
        .into_iter()
        .map(|f| Individual {
            position: start,
            biology: f.biology,
            traits: f.traits,
            brain: Box::new(brain_tabular::TabularBrain::with_defaults(
                seed ^ f.id.value().wrapping_mul(0x9E3779B97F4A7C15),
            )),
            pending: None,
            ticks_to_first_ingest: None,
            tiles_moved: 0,
        })
        .collect();

    let mut deaths = 0u32;

    for tick in 0..ticks {
        food.regenerate_all();
        for ind in individuals.iter_mut() {
            if !ind.biology.is_alive() {
                continue;
            }
            let forage_signal =
                food.nearest_within(ind.position.x, ind.position.y, FOOD_SENSING_RANGE);
            let observation = sense(&ind.biology, forage_signal);
            let action = ind.brain.decide(&observation);

            if let Some((prev_obs, prev_action, prev_reward)) = ind.pending.take() {
                ind.brain.learn(&Experience {
                    observation: prev_obs,
                    action: prev_action,
                    reward: prev_reward,
                    next_observation: observation,
                    next_action: Some(action),
                    terminal: false,
                });
            }

            let before = ind.biology;

            if let ActionKind::Move(_) = action.kind {
                if let Ok(new_position) = evaluate_action(action, true, ind.position, &map) {
                    ind.position = new_position;
                    ind.tiles_moved += 1;
                }
            }

            if !ind.biology.is_alive() {
                continue;
            }
            let _ = ind.biology.adjust_hunger(METABOLIC_HUNGER_PER_TICK);
            let _ = ind.biology.adjust_energy(-METABOLIC_ENERGY_PER_TICK);
            if matches!(action.kind, ActionKind::Ingest) {
                let consumed = food.consume_at(ind.position.x, ind.position.y, 0.3);
                if consumed > 0.0 {
                    let _ = ind.biology.adjust_hunger(-consumed);
                    let _ = ind
                        .biology
                        .adjust_energy(consumed * ENERGY_RESTORED_PER_UNIT_FOOD);
                    if ind.ticks_to_first_ingest.is_none() {
                        ind.ticks_to_first_ingest = Some(tick);
                    }
                }
            }
            apply_metabolic_consequences(&mut ind.biology, &metabolic_config);
            if ind.biology.is_alive() {
                let _ = ind.biology.advance_age(1.0, ind.traits.lifespan_ticks);
            }

            let after = ind.biology;
            let delta = BiologicalDelta::between(&before, &after);
            let reward = calculate_reward(&delta, &RewardWeights::default());

            if after.is_alive() {
                ind.pending = Some((observation, action, reward));
            } else {
                ind.brain.learn(&Experience {
                    observation,
                    action,
                    reward,
                    next_observation: observation,
                    next_action: None,
                    terminal: true,
                });
                ind.pending = None;
                deaths += 1;
            }
        }
    }

    let who_ate: Vec<u32> = individuals
        .iter()
        .filter_map(|i| i.ticks_to_first_ingest)
        .collect();
    let mean_ticks_to_first_ingest = if who_ate.is_empty() {
        None
    } else {
        Some(who_ate.iter().map(|&t| f64::from(t)).sum::<f64>() / who_ate.len() as f64)
    };
    let mean_tiles_moved_per_tick = individuals
        .iter()
        .map(|i| f64::from(i.tiles_moved))
        .sum::<f64>()
        / individuals.len() as f64
        / f64::from(ticks);

    BehaviorMetrics {
        population,
        individuals_who_ever_ate: who_ate.len() as u32,
        mean_ticks_to_first_ingest,
        mean_tiles_moved_per_tick,
        survival_rate: f64::from(population - deaths) / f64::from(population),
    }
}

const DEFAULT_SCARCITY_SEED_BASE: u64 = 900;
const DEFAULT_SCARCITY_SEED_COUNT: u64 = 5;
const DEFAULT_SCARCITY_TICKS: u32 = 1_000;
const DEFAULT_SCARCITY_POPULATION: u32 = 20;

fn collect(config: &ForagingConfig, seeds: &[u64]) -> Vec<BehaviorMetrics> {
    seeds
        .iter()
        .map(|&seed| {
            run_and_measure(
                seed,
                config,
                DEFAULT_SCARCITY_TICKS,
                DEFAULT_SCARCITY_POPULATION,
            )
        })
        .collect()
}

/// Runs the full abundant-vs-scarce comparison across
/// `DEFAULT_SCARCITY_SEED_COUNT` seeds and writes
/// `docs/experiments/scarcity-behavior.md`. Self-contained (does its
/// own stats + report writing) so wiring this into `main.rs`'s CLI
/// dispatch is a single call, not a second copy of the report logic
/// `lib.rs`/other experiments already have.
pub fn run_comparison_and_report() -> std::io::Result<()> {
    let seeds: Vec<u64> = (0..DEFAULT_SCARCITY_SEED_COUNT)
        .map(|i| DEFAULT_SCARCITY_SEED_BASE + i)
        .collect();
    let abundant = collect(&abundant_config(), &seeds);
    let scarce = collect(&scarce_config(), &seeds);

    let abundant_ticks: Vec<f64> = abundant
        .iter()
        .filter_map(|m| m.mean_ticks_to_first_ingest)
        .collect();
    let scarce_ticks: Vec<f64> = scarce
        .iter()
        .filter_map(|m| m.mean_ticks_to_first_ingest)
        .collect();
    let abundant_movement: Vec<f64> = abundant
        .iter()
        .map(|m| m.mean_tiles_moved_per_tick)
        .collect();
    let scarce_movement: Vec<f64> = scarce.iter().map(|m| m.mean_tiles_moved_per_tick).collect();
    let abundant_survival: Vec<f64> = abundant.iter().map(|m| m.survival_rate).collect();
    let scarce_survival: Vec<f64> = scarce.iter().map(|m| m.survival_rate).collect();

    let ticks_t = if abundant_ticks.len() >= 2 && scarce_ticks.len() >= 2 {
        crate::welch_t_statistic(&abundant_ticks, &scarce_ticks)
    } else {
        None
    };
    let movement_t = crate::welch_t_statistic(&abundant_movement, &scarce_movement);
    let survival_t = crate::welch_t_statistic(&abundant_survival, &scarce_survival);

    let mut report = String::new();
    report.push_str("# Scarcity and Learned Behaviour\n\n");
    report.push_str(
        "Master acceptance criterion: \"resource depletion changes learned behaviour.\" ",
    );
    report.push_str("Generated by `applications/experiment-runner` — regenerate with `make experiment-scarcity`.\n\n");
    report.push_str(&format!(
        "## Setup\n\n- World seeds: {seeds:?}\n- Ticks per run: {DEFAULT_SCARCITY_TICKS}, Population: {DEFAULT_SCARCITY_POPULATION} (single region, no migration/reproduction — this experiment isolates individual foraging behaviour)\n- Abundant: placement_probability={}, regeneration_rate={}\n- Scarce: placement_probability={}, regeneration_rate={}\n\n",
        abundant_config().placement_probability,
        abundant_config().patch_regeneration_rate,
        scarce_config().placement_probability,
        scarce_config().patch_regeneration_rate,
    ));
    report.push_str("## Aggregate results (mean ± sample std. dev. across seeds)\n\n");
    report.push_str(
        "| Metric | Abundant | Scarce | Welch's t (scarce vs. abundant) |\n|---|---|---|---|\n",
    );
    report.push_str(&format!(
        "| Survival rate | {:.4} ± {:.4} | {:.4} ± {:.4} | {} |\n",
        crate::mean(&abundant_survival),
        crate::sample_std_dev(&abundant_survival),
        crate::mean(&scarce_survival),
        crate::sample_std_dev(&scarce_survival),
        survival_t.map_or_else(
            || "N/A (insufficient variance/samples)".to_string(),
            |t| format!("{t:.2}")
        ),
    ));
    report.push_str(&format!(
        "| Mean tiles moved/tick (search effort) | {:.4} ± {:.4} | {:.4} ± {:.4} | {} |\n",
        crate::mean(&abundant_movement),
        crate::sample_std_dev(&abundant_movement),
        crate::mean(&scarce_movement),
        crate::sample_std_dev(&scarce_movement),
        movement_t.map_or_else(
            || "N/A (insufficient variance/samples)".to_string(),
            |t| format!("{t:.2}")
        ),
    ));
    if abundant_ticks.len() >= 2 && scarce_ticks.len() >= 2 {
        report.push_str(&format!(
            "| Mean ticks to first successful Ingest | {:.1} ± {:.1} | {:.1} ± {:.1} | {} |\n",
            crate::mean(&abundant_ticks),
            crate::sample_std_dev(&abundant_ticks),
            crate::mean(&scarce_ticks),
            crate::sample_std_dev(&scarce_ticks),
            ticks_t.map_or_else(|| "N/A".to_string(), |t| format!("{t:.2}")),
        ));
    } else {
        report.push_str(&format!(
            "| Mean ticks to first successful Ingest | insufficient data ({} abundant seeds, {} scarce seeds had any individual eat) | — | — |\n",
            abundant_ticks.len(),
            scarce_ticks.len(),
        ));
    }
    report.push('\n');

    report.push_str("## Verdict\n\n");
    // Three distinct, not-interchangeable questions: does the brain
    // search *differently* under scarcity (movement/search-effort —
    // the one direct behavioural-strategy metric); does it take longer
    // to succeed (time-to-first-food — a consequence of the
    // environment, not necessarily a strategy change); and does it
    // survive less (an outcome, several steps downstream of either).
    // Conflating "outcome differs" with "learned behaviour differs"
    // would overclaim — report each on its own terms.
    let search_strategy_differs = movement_t.is_some_and(|t| t.abs() > 2.0);
    let outcome_differs =
        survival_t.is_some_and(|t| t.abs() > 2.0) || ticks_t.is_some_and(|t| t.abs() > 2.0);
    report.push_str(&format!(
        "**Search strategy (movement rate): {}** — Welch's t = {}. ",
        if search_strategy_differs {
            "differs"
        } else {
            "does not measurably differ"
        },
        movement_t.map_or_else(|| "N/A".to_string(), |t| format!("{t:.2}")),
    ));
    if search_strategy_differs {
        report.push_str("Tabular SARSA's wandering rate itself changes under scarcity — a real adaptive search-strategy effect.\n\n");
    } else {
        report.push_str("Tabular SARSA moves at essentially the same rate whether food is abundant or scarce — there is no evidence of an adaptive search strategy here; the reward model has no direct search-effort term (only biological-state deltas), so there is no explicit pressure to search *differently*.\n\n");
    }
    report.push_str(&format!(
        "**Outcomes (time-to-first-food, survival): {}.** Time-to-first-food t = {}, survival t = {}. ",
        if outcome_differs { "differ sharply" } else { "do not differ" },
        ticks_t.map_or_else(|| "N/A".to_string(), |t| format!("{t:.2}")),
        survival_t.map_or_else(|| "N/A".to_string(), |t| format!("{t:.2}")),
    ));
    if outcome_differs && !search_strategy_differs {
        report.push_str(
            "**Honest reading: scarcity changes what happens to individuals, but not how they search for food.** \
             With the same unchanged search behaviour, scarcer food mechanically means longer to find it and more \
             deaths before finding it — a consequence of the environment acting on a fixed strategy, not evidence \
             the strategy itself adapted. This is a narrower, more precise claim than \"scarcity changes learned \
             behaviour\" — the master criterion as originally framed is not satisfied by this result; only an \
             outcome-level effect is.\n",
        );
    } else if outcome_differs && search_strategy_differs {
        report.push_str(
            "**Honest reading: both behaviour and outcome differ under scarcity** — a stronger result than outcome \
             alone, consistent with the master criterion as framed.\n",
        );
    } else {
        report.push_str(
            "**Honest reading: no clear separation at this scale**, in either strategy or outcome. A genuine null \
             result, reported as such — a longer run or a more extreme scarcity gap might surface an effect this \
             window does not.\n",
        );
    }
    report.push_str(&format!(
        "\nOnly {} seeds back this; treat any of the above as a hypothesis worth confirming with more, not a settled result.\n",
        seeds.len(),
    ));

    std::fs::write("docs/experiments/scarcity-behavior.md", report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn abundant_and_scarce_configs_are_actually_different() {
        let a = abundant_config();
        let s = scarce_config();
        assert!(a.placement_probability > s.placement_probability);
        assert!(a.patch_regeneration_rate > s.patch_regeneration_rate);
    }

    #[test]
    fn a_short_run_in_each_condition_completes_without_panicking() {
        let abundant = run_and_measure(900, &abundant_config(), 150, 10);
        let scarce = run_and_measure(900, &scarce_config(), 150, 10);
        assert_eq!(abundant.population, 10);
        assert_eq!(scarce.population, 10);
    }

    #[test]
    fn an_individual_who_never_eats_is_excluded_from_the_mean_not_counted_as_zero() {
        // No food placed at all (the extreme, not the real "scarce"
        // condition) — nobody can ever have a `ticks_to_first_ingest`,
        // so the mean must be None, never a misleadingly-low 0.0.
        let starved = ForagingConfig {
            placement_probability: 0.0,
            ..abundant_config()
        };
        let metrics = run_and_measure(900, &starved, 100, 5);
        assert_eq!(metrics.individuals_who_ever_ate, 0);
        assert_eq!(metrics.mean_ticks_to_first_ingest, None);
    }

    #[test]
    fn survival_rate_is_a_valid_fraction() {
        let metrics = run_and_measure(900, &abundant_config(), 150, 10);
        assert!(metrics.survival_rate >= 0.0 && metrics.survival_rate <= 1.0);
    }
}
