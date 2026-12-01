//! Tabular SARSA: bounded sparse Q-table, state discretisation,
//! epsilon-greedy exploration (SPEC-survival-learning.md §21.2).
//!
//! A dense table over all 64 continuous `Observation` dimensions is
//! explicitly infeasible (the source material calls this out directly)
//! — this is a *sparse* table keyed only on states actually visited,
//! with a bounded capacity and deterministic least-recently-touched
//! eviction once that bound is exceeded.

use brain_api::{action_index, ALL_ACTIONS};
use motor::ActionIntent;
use senses::{Observation, TOTAL_LEN};
use std::collections::{BTreeSet, HashMap};

/// Tunable knobs for [`TabularBrain`]. See `docs/mechanics/brain.md`
/// for what each one actually changes.
#[derive(Debug, Clone, PartialEq)]
pub struct TabularConfig {
    /// SARSA's alpha.
    pub learning_rate: f32,
    /// SARSA's gamma.
    pub discount_factor: f32,
    /// Probability of taking a uniformly random action instead of the
    /// current best-known one, per `decide()` call.
    pub exploration_rate: f32,
    /// How many discrete buckets each of the 64 observation dimensions
    /// is quantized into on each side of zero (so the real per-dimension
    /// bucket count is `2 * buckets_per_dimension + 1`).
    pub buckets_per_dimension: u8,
    /// Once the Q-table holds this many `(state, action)` entries,
    /// inserting a new one evicts whichever entry was least recently
    /// written to.
    ///
    /// Default is 500, sized against the *population*, not just one
    /// individual: each entry lives in three structures now (`q_values`,
    /// `last_written_at`, and `write_order`, the `BTreeSet` added for
    /// O(log n) eviction), and region-node's `FOUNDERS_PER_REGION` is
    /// 20 — at the old default of 2,000, 20 founders' worth of
    /// Q-tables alone came to ~8.5 MiB on the ESP32-S3's real 32-bit
    /// target, *more than the entire 8 MiB PSRAM budget* before
    /// geography, the consensus log, or network buffers. 500 keeps 20
    /// founders' worth under ~2.2 MiB total, leaving real headroom (not
    /// just "doesn't immediately crash") for everything else sharing
    /// PSRAM and for population growth once reproduction is wired into
    /// region-node's live loop. See
    /// `docs/hardware/flash-and-memory-budget.md` for the full
    /// calculation and
    /// `founder_population_worst_case_fits_the_esp32_s3_psram_budget`
    /// for the test that pins this bound — raise this only after
    /// re-running that math, not by feel.
    pub max_q_table_entries: usize,
}

impl Default for TabularConfig {
    fn default() -> Self {
        Self {
            learning_rate: 0.1,
            discount_factor: 0.9,
            exploration_rate: 0.1,
            buckets_per_dimension: 5,
            max_q_table_entries: 500,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct StateKey([i8; TOTAL_LEN]);

fn discretize(observation: &Observation, buckets_per_dimension: u8) -> StateKey {
    let bound = buckets_per_dimension as f32;
    let mut key = [0i8; TOTAL_LEN];
    for (i, v) in observation.all_values().enumerate() {
        key[i] = (v * bound).round().clamp(-bound, bound) as i8;
    }
    StateKey(key)
}

type QKey = (StateKey, usize);

/// Returned by [`TabularBrain::from_snapshot`] when the bytes can't be
/// restored into a working brain.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum FromSnapshotError {
    #[error("snapshot is tagged {found:?}, not Tabular — wrong brain type for this restore path")]
    WrongArchitecture { found: brain_api::BrainArchitecture },
    #[error("failed to decode snapshot payload: {message}")]
    Decode { message: String },
}

/// Tabular SARSA brain. See the module docs and `docs/mechanics/brain.md`
/// for the discretisation scheme, update rule, and eviction policy.
pub struct TabularBrain {
    config: TabularConfig,
    rng: brain_api::Xorshift64Rng,
    q_values: HashMap<QKey, f32>,
    /// Monotonically increasing per-write counter, used only to find
    /// the least-recently-*written* entry when evicting. A `decide()`
    /// read never touches this — only `learn()` writes do.
    last_written_at: HashMap<QKey, u64>,
    /// The same information as `last_written_at`, indexed the other way
    /// round as `(clock, key)` pairs, so eviction can find the globally
    /// oldest entry in O(log n) via `.iter().next()` instead of an O(n)
    /// scan over every entry in `last_written_at` — the naive scan was
    /// re-run on every single learn() once a brain hit its capacity, so
    /// its cost scaled with the full table size (up to
    /// `max_q_table_entries`) on every tick for the rest of that
    /// individual's life, not just once.
    write_order: BTreeSet<(u64, QKey)>,
    clock: u64,
}

impl TabularBrain {
    pub fn new(seed: u64, config: TabularConfig) -> Self {
        Self {
            config,
            rng: brain_api::Xorshift64Rng::new(seed),
            q_values: HashMap::new(),
            last_written_at: HashMap::new(),
            write_order: BTreeSet::new(),
            clock: 0,
        }
    }

    /// Records that `key` was just written at `clock`, keeping
    /// `last_written_at` and `write_order` in sync — a key already
    /// present must have its *old* `(clock, key)` entry removed from
    /// `write_order` first, or eviction would see a stale, no-longer-
    /// accurate position for it alongside the new one.
    fn record_write(&mut self, key: QKey, clock: u64) {
        if let Some(&old_clock) = self.last_written_at.get(&key) {
            self.write_order.remove(&(old_clock, key));
        }
        self.last_written_at.insert(key, clock);
        self.write_order.insert((clock, key));
    }

    pub fn with_defaults(seed: u64) -> Self {
        Self::new(seed, TabularConfig::default())
    }

    /// Reconstruct a brain from a previously captured
    /// [`brain_api::BrainSnapshot`] — the live restore path checkpoint
    /// round-tripping actually uses, not just an assertion that bytes
    /// exist. `seed` reseeds the exploration RNG fresh (the snapshot
    /// doesn't capture RNG state — restored exploration *noise* won't
    /// replay bit-for-bit, but every learned Q-value does).
    ///
    /// Eviction *recency order* is not preserved across a round-trip:
    /// each restored entry gets a freshly assigned, incrementing clock
    /// value in snapshot (originally-written) order, not its real
    /// original write time — so a later eviction treats "earliest in
    /// the snapshot" as "oldest", which may not match genuine
    /// chronological write order from before the snapshot was taken.
    /// This is a deliberate, documented scope limit, not a silent bug —
    /// see `docs/mechanics/brain.md`.
    pub fn from_snapshot(
        snapshot: &brain_api::BrainSnapshot,
        seed: u64,
        config: TabularConfig,
    ) -> Result<Self, FromSnapshotError> {
        if snapshot.architecture != brain_api::BrainArchitecture::Tabular {
            return Err(FromSnapshotError::WrongArchitecture {
                found: snapshot.architecture,
            });
        }
        let entries: Vec<(Vec<i8>, usize, f32)> =
            postcard::from_bytes(&snapshot.payload).map_err(|err| FromSnapshotError::Decode {
                message: err.to_string(),
            })?;

        let mut brain = Self::new(seed, config);
        for (state_vec, action, q) in entries {
            let mut state = [0i8; TOTAL_LEN];
            if state_vec.len() != TOTAL_LEN {
                return Err(FromSnapshotError::Decode {
                    message: format!(
                        "state vector has {} entries, expected {}",
                        state_vec.len(),
                        TOTAL_LEN
                    ),
                });
            }
            state.copy_from_slice(&state_vec);
            let key = (StateKey(state), action);
            brain.q_values.insert(key, q);
            brain.clock += 1;
            let clock = brain.clock;
            brain.record_write(key, clock);
        }
        Ok(brain)
    }

    pub fn config(&self) -> &TabularConfig {
        &self.config
    }

    /// Decode a [`brain_api::BrainSnapshot`] into a human-observable
    /// [`brain_api::CognitiveSummary`], for an observability tool that
    /// doesn't know (and doesn't need) the original [`TabularConfig`]
    /// — unlike [`Self::from_snapshot`], which reconstructs a working
    /// brain, this only reads the raw entries. Per-action stats are
    /// computed over that action's learned `|Q|` values across every
    /// visited state.
    pub fn summarize(
        snapshot: &brain_api::BrainSnapshot,
    ) -> Result<brain_api::CognitiveSummary, FromSnapshotError> {
        if snapshot.architecture != brain_api::BrainArchitecture::Tabular {
            return Err(FromSnapshotError::WrongArchitecture {
                found: snapshot.architecture,
            });
        }
        let entries: Vec<(Vec<i8>, usize, f32)> =
            postcard::from_bytes(&snapshot.payload).map_err(|err| FromSnapshotError::Decode {
                message: err.to_string(),
            })?;

        let mut by_action: HashMap<usize, Vec<f32>> = HashMap::new();
        for (_state, action, q) in &entries {
            by_action.entry(*action).or_default().push(q.abs());
        }

        let mut per_action: Vec<brain_api::ActionValueStats> = by_action
            .into_iter()
            .map(|(action_index, abs_values)| {
                let count = abs_values.len() as f32;
                let sum: f32 = abs_values.iter().sum();
                brain_api::ActionValueStats {
                    action_index,
                    mean_abs: sum / count,
                    max_abs: abs_values.iter().cloned().fold(f32::MIN, f32::max),
                    min_abs: abs_values.iter().cloned().fold(f32::MAX, f32::min),
                }
            })
            .collect();
        per_action.sort_by_key(|s| s.action_index);

        Ok(brain_api::CognitiveSummary {
            architecture: brain_api::BrainArchitecture::Tabular,
            learned_entries: Some(entries.len()),
            per_action,
        })
    }

    /// Current entry count — exposed so tests (and future telemetry)
    /// can observe the bound actually holding, not just trust it does.
    pub fn q_table_len(&self) -> usize {
        self.q_values.len()
    }

    /// The learned value for `(observation, action)`, or `0.0` if never
    /// visited — the same default `learn`/`decide` use internally.
    /// Exposed for inspection/testing; not required for normal operation.
    pub fn q_value(&self, observation: &Observation, action: motor::ActionKind) -> f32 {
        let key = (
            discretize(observation, self.config.buckets_per_dimension),
            action_index(action),
        );
        *self.q_values.get(&key).unwrap_or(&0.0)
    }

    fn q_value_at(&self, key: QKey) -> f32 {
        *self.q_values.get(&key).unwrap_or(&0.0)
    }

    fn evict_least_recently_written_if_over_capacity(&mut self) {
        while self.q_values.len() > self.config.max_q_table_entries {
            let Some(&(clock, lru_key)) = self.write_order.iter().next() else {
                break;
            };
            self.q_values.remove(&lru_key);
            self.last_written_at.remove(&lru_key);
            self.write_order.remove(&(clock, lru_key));
        }
    }
}

impl brain_api::Brain for TabularBrain {
    fn decide(&mut self, observation: &Observation) -> ActionIntent {
        let state = discretize(observation, self.config.buckets_per_dimension);
        let roll = self.rng.next_f32_unit();
        let chosen_index = if roll < self.config.exploration_rate {
            self.rng.next_index(ALL_ACTIONS.len())
        } else {
            let mut best_index = 0;
            let mut best_value = self.q_value_at((state, 0));
            for index in 1..ALL_ACTIONS.len() {
                let value = self.q_value_at((state, index));
                if value > best_value {
                    best_value = value;
                    best_index = index;
                }
            }
            best_index
        };
        ActionIntent {
            kind: ALL_ACTIONS[chosen_index],
        }
    }

    fn learn(&mut self, experience: &brain_api::Experience) {
        let state = discretize(&experience.observation, self.config.buckets_per_dimension);
        let action_idx = action_index(experience.action.kind);
        let key = (state, action_idx);
        let current_q = self.q_value_at(key);

        // SPEC-survival-learning.md §21.2: terminal states have a
        // future action value of exactly zero, regardless of whatever
        // next_action/next_observation happen to be set to.
        let next_value = if experience.terminal {
            0.0
        } else {
            match experience.next_action {
                Some(next_action) => {
                    let next_state = discretize(
                        &experience.next_observation,
                        self.config.buckets_per_dimension,
                    );
                    self.q_value_at((next_state, action_index(next_action.kind)))
                }
                None => 0.0,
            }
        };

        let updated_q = current_q
            + self.config.learning_rate
                * (experience.reward + self.config.discount_factor * next_value - current_q);

        self.q_values.insert(key, updated_q);
        self.clock += 1;
        let clock = self.clock;
        self.record_write(key, clock);
        self.evict_least_recently_written_if_over_capacity();
    }

    fn snapshot(&self) -> brain_api::BrainSnapshot {
        // Serialize as a flat Vec rather than exposing StateKey's
        // internal array type through serde directly — keeps the wire
        // format decoupled from this crate's private representation.
        let mut entries: Vec<(Vec<i8>, usize, f32)> = self
            .q_values
            .iter()
            .map(|(&(StateKey(state), action), &q)| (state.to_vec(), action, q))
            .collect();
        // `q_values` is a HashMap: its iteration order depends on a
        // per-instance random hasher seed, not just its contents. Two
        // brains with identical learned state (built via a different
        // sequence of `learn()` calls) must still produce identical
        // snapshot bytes — sorting by the key (state, action), never
        // by the f32 Q-value itself (which has no total order), makes
        // the byte output a pure function of content, not insertion
        // history or hasher randomness.
        entries.sort_by(|a, b| (&a.0, a.1).cmp(&(&b.0, b.1)));
        let payload = postcard::to_allocvec(&entries).expect("Q-table entries always serialize");
        brain_api::BrainSnapshot {
            architecture: brain_api::BrainArchitecture::Tabular,
            payload,
        }
    }
}

/// Worst-case byte footprint of one individual's Q-table at `entries`
/// capacity, on a `usize_bytes`-wide target (4 for the ESP32-S3's
/// Xtensa target, 8 for a typical desktop/server host). Exposed so a
/// deployment binary (see `region-node`) can print the real memory
/// consequence of whatever `--max-q-table-entries`/`--founders-per-region`
/// it was started with, not just so this crate's own tests can check
/// it in isolation.
///
/// Three structures hold one entry each per (state, action) pair --
/// `q_values`, `last_written_at`, and `write_order` (the
/// `BTreeSet<(u64, QKey)>` added for O(log n) eviction; see
/// `TabularBrain::record_write`'s doc comment) -- not two. This
/// undercounts by ignoring `HashMap`/`BTreeSet`'s own per-slot/per-node
/// bookkeeping (which only adds more margin, not less) and, when
/// `usize_bytes` is 8, overcounts relative to the ESP32's real 4-byte
/// `usize` -- the point is pinning a believable bound, not a
/// byte-exact prediction.
pub fn worst_case_q_table_bytes(entries: usize, usize_bytes: usize) -> usize {
    let key_size = senses::TOTAL_LEN + usize_bytes;
    let q_values_entry = key_size + std::mem::size_of::<f32>();
    let last_written_entry = key_size + std::mem::size_of::<u64>();
    let write_order_entry = std::mem::size_of::<u64>() + key_size;
    entries * (q_values_entry + last_written_entry + write_order_entry)
}

#[cfg(test)]
mod tests {
    use super::*;
    use brain_api::{Brain, Experience};

    fn observation_with_internal_0(value: f32) -> Observation {
        let mut internal = [0.0; senses::INTERNAL_LEN];
        internal[0] = value;
        Observation::new(
            internal,
            [0.0; senses::VISUAL_LEN],
            [0.0; senses::AUDITORY_LEN],
            [0.0; senses::TACTILE_LEN],
            [0.0; senses::SMELL_LEN],
        )
    }

    #[test]
    fn sarsa_update_matches_the_hand_computed_formula_for_a_fresh_state() {
        let mut brain = TabularBrain::new(
            1,
            TabularConfig {
                learning_rate: 0.5,
                discount_factor: 0.9,
                exploration_rate: 0.0,
                buckets_per_dimension: 5,
                max_q_table_entries: 100,
            },
        );
        let obs1 = observation_with_internal_0(0.4);
        let obs2 = observation_with_internal_0(0.6);
        let action_a = ALL_ACTIONS[0];
        let action_b = ALL_ACTIONS[1];

        // Q(s,a) = 0 + 0.5 * (10.0 + 0.9*0 - 0) = 5.0
        brain.learn(&Experience {
            observation: obs1,
            action: ActionIntent { kind: action_a },
            reward: 10.0,
            next_observation: obs2,
            next_action: Some(ActionIntent { kind: action_b }),
            terminal: false,
        });
        assert_eq!(brain.q_value(&obs1, action_a), 5.0);
    }

    #[test]
    fn sarsa_update_uses_the_prior_q_value_as_its_starting_point() {
        let mut brain = TabularBrain::new(
            1,
            TabularConfig {
                learning_rate: 0.5,
                discount_factor: 0.9,
                exploration_rate: 0.0,
                buckets_per_dimension: 5,
                max_q_table_entries: 100,
            },
        );
        let obs1 = observation_with_internal_0(0.4);
        let obs2 = observation_with_internal_0(0.6);
        let action_a = ALL_ACTIONS[0];
        let action_b = ALL_ACTIONS[1];

        brain.learn(&Experience {
            observation: obs1,
            action: ActionIntent { kind: action_a },
            reward: 10.0,
            next_observation: obs2,
            next_action: Some(ActionIntent { kind: action_b }),
            terminal: false,
        });
        assert_eq!(brain.q_value(&obs1, action_a), 5.0);

        // Q(s,a) = 5.0 + 0.5 * (4.0 + 0.9*0 - 5.0) = 5.0 + 0.5*(-1.0) = 4.5
        // (next_value is 0 here too: obs2/action_b was never learned on
        // its own, only read, so it's still at its default of 0.0.)
        brain.learn(&Experience {
            observation: obs1,
            action: ActionIntent { kind: action_a },
            reward: 4.0,
            next_observation: obs2,
            next_action: Some(ActionIntent { kind: action_b }),
            terminal: false,
        });
        assert_eq!(brain.q_value(&obs1, action_a), 4.5);
    }

    #[test]
    fn terminal_experiences_ignore_next_action_value_entirely() {
        let mut brain = TabularBrain::new(
            1,
            TabularConfig {
                learning_rate: 1.0,
                discount_factor: 0.9,
                exploration_rate: 0.0,
                buckets_per_dimension: 5,
                max_q_table_entries: 100,
            },
        );
        let obs1 = observation_with_internal_0(0.4);
        let obs2 = observation_with_internal_0(0.6);
        let action_a = ALL_ACTIONS[0];
        let action_b = ALL_ACTIONS[1];

        // Pre-seed a large Q-value at (obs2, action_b) so a non-terminal
        // update would clearly be pulled toward it if next_value were
        // used — then prove the terminal update ignores it completely.
        brain.learn(&Experience {
            observation: obs2,
            action: ActionIntent { kind: action_b },
            reward: 1_000_000.0,
            next_observation: obs2,
            next_action: None,
            terminal: true,
        });
        assert!(brain.q_value(&obs2, action_b) > 900_000.0);

        // learning_rate = 1.0, so Q(s,a) becomes exactly
        // reward + gamma*0 - 0 = reward, regardless of the huge value
        // sitting at (obs2, action_b) above, because terminal=true
        // forces next_value to 0 even though next_action is Some.
        brain.learn(&Experience {
            observation: obs1,
            action: ActionIntent { kind: action_a },
            reward: 7.0,
            next_observation: obs2,
            next_action: Some(ActionIntent { kind: action_b }),
            terminal: true,
        });
        assert_eq!(brain.q_value(&obs1, action_a), 7.0);
    }

    #[test]
    fn decide_is_deterministic_for_a_fresh_state_with_zero_exploration() {
        // All Q-values tie at 0.0 for a never-seen state, so the
        // lowest-index action must always win — not an arbitrary
        // HashMap iteration order.
        let mut brain = TabularBrain::new(
            42,
            TabularConfig {
                exploration_rate: 0.0,
                ..TabularConfig::default()
            },
        );
        let obs = observation_with_internal_0(0.0);
        for _ in 0..20 {
            assert_eq!(brain.decide(&obs).kind, ALL_ACTIONS[0]);
        }
    }

    #[test]
    fn decide_greedily_prefers_a_learned_higher_value_action() {
        let mut brain = TabularBrain::new(
            1,
            TabularConfig {
                exploration_rate: 0.0,
                ..TabularConfig::default()
            },
        );
        let obs = observation_with_internal_0(0.2);
        let preferred = ALL_ACTIONS[5];

        brain.learn(&Experience {
            observation: obs,
            action: ActionIntent { kind: preferred },
            reward: 100.0,
            next_observation: obs,
            next_action: None,
            terminal: true,
        });

        for _ in 0..20 {
            assert_eq!(brain.decide(&obs).kind, preferred);
        }
    }

    #[test]
    fn full_exploration_rate_ignores_learned_values_entirely() {
        let mut brain = TabularBrain::new(
            1,
            TabularConfig {
                exploration_rate: 1.0,
                ..TabularConfig::default()
            },
        );
        let obs = observation_with_internal_0(0.2);
        let preferred = ALL_ACTIONS[5];
        brain.learn(&Experience {
            observation: obs,
            action: ActionIntent { kind: preferred },
            reward: 100.0,
            next_observation: obs,
            next_action: None,
            terminal: true,
        });

        let seen: std::collections::HashSet<usize> = (0..200)
            .map(|_| action_index(brain.decide(&obs).kind))
            .collect();
        assert!(
            seen.len() > 1,
            "epsilon=1.0 should never settle on the learned best action alone"
        );
    }

    #[test]
    fn discretisation_is_stable_same_observation_always_maps_to_the_same_learned_behavior() {
        let mut brain = TabularBrain::new(
            1,
            TabularConfig {
                exploration_rate: 0.0,
                ..TabularConfig::default()
            },
        );
        let obs = observation_with_internal_0(0.37);
        let preferred = ALL_ACTIONS[3];
        brain.learn(&Experience {
            observation: obs,
            action: ActionIntent { kind: preferred },
            reward: 50.0,
            next_observation: obs,
            next_action: None,
            terminal: true,
        });
        // A fresh Observation value with identical contents (not the
        // same in-memory instance) must discretise to the same bucket
        // and therefore see the same learned value.
        let same_obs_again = observation_with_internal_0(0.37);
        for _ in 0..10 {
            assert_eq!(brain.decide(&same_obs_again).kind, preferred);
        }
    }

    #[test]
    fn default_max_q_table_entries_worst_case_fits_an_embedded_ram_budget() {
        let worst_case_bytes = worst_case_q_table_bytes(
            TabularConfig::default().max_q_table_entries,
            std::mem::size_of::<usize>(),
        );

        // One individual's Q-table alone must stay well under 1 MiB, to
        // leave real headroom for everything else sharing the ESP32-S3's
        // 8 MiB of PSRAM (geography/ecology/other individuals/network
        // buffers/consensus log) — not just "doesn't crash on a desktop".
        assert!(
            worst_case_bytes < 1024 * 1024,
            "default max_q_table_entries={} has a worst-case footprint of {} bytes (>1 MiB) \
             for a single individual's Q-table alone",
            TabularConfig::default().max_q_table_entries,
            worst_case_bytes
        );
    }

    /// The test the single-individual budget above can't catch:
    /// per-individual footprint times *population* against the real
    /// ESP32-S3-N16R8's 8 MiB of PSRAM. A single individual fitting in
    /// under 1 MiB said nothing about whether a whole region's founders
    /// fit — at the old default of 2,000 entries, on the real 32-bit
    /// target, they didn't: 20 founders (region-node's
    /// `FOUNDERS_PER_REGION`) came to ~8.5 MiB for Q-tables alone, more
    /// than the entire PSRAM budget before geography, the consensus
    /// log, network buffers, or any population growth from reproduction
    /// (not yet wired into region-node's live loop, but planned).
    ///
    /// Resolved by lowering `max_q_table_entries` to 500 (see its doc
    /// comment). This asserts real headroom, not just "technically
    /// fits": the whole founder population's Q-tables must stay under
    /// half of PSRAM, leaving the other half for everything else
    /// sharing it and for future population growth. See
    /// `docs/hardware/flash-and-memory-budget.md`.
    #[test]
    fn founder_population_worst_case_fits_the_esp32_s3_psram_budget_with_headroom() {
        const FOUNDERS_PER_REGION: usize = 20; // region-node's own constant; kept in sync manually, there's no shared crate to import it from here
        const ESP32_S3_PSRAM_BYTES: usize = 8 * 1024 * 1024;
        const USIZE_BYTES_ON_ESP32: usize = 4; // Xtensa is a 32-bit target
        const HEADROOM_BUDGET_BYTES: usize = ESP32_S3_PSRAM_BYTES / 2;

        let per_individual = worst_case_q_table_bytes(
            TabularConfig::default().max_q_table_entries,
            USIZE_BYTES_ON_ESP32,
        );
        let population_total = per_individual * FOUNDERS_PER_REGION;

        assert!(
            population_total < HEADROOM_BUDGET_BYTES,
            "{FOUNDERS_PER_REGION} founders x {} Q-table entries each = {:.2} MiB of \
             worst-case Q-table memory -- must stay under {:.0} MiB (half of the \
             ESP32-S3's {} MiB PSRAM) to leave real headroom for geography/consensus \
             log/network buffers/population growth, not just barely avoid an \
             immediate crash -- lower max_q_table_entries, lower founder/population \
             count, or both",
            TabularConfig::default().max_q_table_entries,
            population_total as f64 / (1024.0 * 1024.0),
            HEADROOM_BUDGET_BYTES as f64 / (1024.0 * 1024.0),
            ESP32_S3_PSRAM_BYTES / (1024 * 1024),
        );
    }

    #[test]
    fn q_table_never_exceeds_its_configured_capacity_under_sustained_novel_states() {
        let mut brain = TabularBrain::new(
            1,
            TabularConfig {
                max_q_table_entries: 10,
                ..TabularConfig::default()
            },
        );
        for i in 0..500 {
            // Each distinct raw value should discretise to a distinct
            // bucket (buckets_per_dimension=5 default spans a coarse
            // but real range), guaranteeing genuinely novel states.
            let obs = observation_with_internal_0((i as f32 / 10.0) % 1.0 - 0.5);
            brain.learn(&Experience {
                observation: obs,
                action: ActionIntent {
                    kind: ALL_ACTIONS[0],
                },
                reward: 1.0,
                next_observation: obs,
                next_action: None,
                terminal: true,
            });
            assert!(
                brain.q_table_len() <= 10,
                "table grew to {} entries, exceeding max_q_table_entries=10",
                brain.q_table_len()
            );
        }
    }

    #[test]
    fn eviction_removes_the_least_recently_written_entry_deterministically() {
        let mut brain = TabularBrain::new(
            1,
            TabularConfig {
                max_q_table_entries: 3,
                exploration_rate: 0.0,
                // learning_rate=1.0 so each learn() call fully
                // overwrites Q to exactly `reward` (see the SARSA
                // formula: current_q + 1.0*(reward - current_q) ==
                // reward), making the expected values below exact
                // regardless of how many times a state was refreshed.
                learning_rate: 1.0,
                ..TabularConfig::default()
            },
        );
        let action = ALL_ACTIONS[0];
        let obs1 = observation_with_internal_0(-0.8);
        let obs2 = observation_with_internal_0(-0.4);
        let obs3 = observation_with_internal_0(0.0);
        let obs4 = observation_with_internal_0(0.4);

        let learn_once = |brain: &mut TabularBrain, obs: Observation| {
            brain.learn(&Experience {
                observation: obs,
                action: ActionIntent { kind: action },
                reward: 1.0,
                next_observation: obs,
                next_action: None,
                terminal: true,
            });
        };

        learn_once(&mut brain, obs1); // written_at tick 1
        learn_once(&mut brain, obs2); // written_at tick 2
        learn_once(&mut brain, obs3); // written_at tick 3, table full (3/3)
        learn_once(&mut brain, obs1); // refresh obs1 -> written_at tick 4

        assert_eq!(brain.q_table_len(), 3);

        learn_once(&mut brain, obs4); // new entry forces eviction of the LRU

        assert_eq!(brain.q_table_len(), 3);
        // obs2 was least-recently-written (tick 2) at the moment obs4
        // was inserted, so it — not obs1 or obs3 — must be the one
        // evicted; querying it now returns the default 0.0, not its
        // learned 1.0.
        assert_eq!(brain.q_value(&obs2, action), 0.0);
        assert_eq!(brain.q_value(&obs1, action), 1.0);
        assert_eq!(brain.q_value(&obs3, action), 1.0);
        assert_eq!(brain.q_value(&obs4, action), 1.0);
    }

    #[test]
    fn snapshot_reports_the_tabular_architecture_and_a_nonempty_payload_once_trained() {
        let mut brain = TabularBrain::with_defaults(1);
        let obs = observation_with_internal_0(0.1);
        brain.learn(&Experience {
            observation: obs,
            action: ActionIntent {
                kind: ALL_ACTIONS[0],
            },
            reward: 1.0,
            next_observation: obs,
            next_action: None,
            terminal: true,
        });
        let snapshot = brain.snapshot();
        assert_eq!(snapshot.architecture, brain_api::BrainArchitecture::Tabular);
        assert!(!snapshot.payload.is_empty());
    }

    #[test]
    fn works_through_a_boxed_dyn_brain_trait_object() {
        let mut brain: Box<dyn Brain> = Box::new(TabularBrain::with_defaults(1));
        let obs = observation_with_internal_0(0.0);
        let intent = brain.decide(&obs);
        assert!(ALL_ACTIONS.contains(&intent.kind));
    }

    #[test]
    fn from_snapshot_restores_every_learned_q_value_exactly() {
        let mut brain = TabularBrain::with_defaults(1);
        let action = ALL_ACTIONS[0];
        for i in 0..10 {
            let obs = observation_with_internal_0(i as f32 * 0.05);
            brain.learn(&Experience {
                observation: obs,
                action: ActionIntent { kind: action },
                reward: i as f32,
                next_observation: obs,
                next_action: None,
                terminal: true,
            });
        }
        let snapshot = brain.snapshot();
        let restored =
            TabularBrain::from_snapshot(&snapshot, 999, TabularConfig::default()).unwrap();

        assert_eq!(restored.q_table_len(), brain.q_table_len());
        for i in 0..10 {
            let obs = observation_with_internal_0(i as f32 * 0.05);
            assert_eq!(
                restored.q_value(&obs, action),
                brain.q_value(&obs, action),
                "restored Q-value for entry {i} must exactly match the original"
            );
        }
    }

    #[test]
    fn from_snapshot_rejects_a_random_architecture_snapshot() {
        let wrong = brain_api::BrainSnapshot {
            architecture: brain_api::BrainArchitecture::Random,
            payload: Vec::new(),
        };
        let result = TabularBrain::from_snapshot(&wrong, 1, TabularConfig::default());
        assert!(matches!(
            result,
            Err(FromSnapshotError::WrongArchitecture {
                found: brain_api::BrainArchitecture::Random
            })
        ));
    }

    #[test]
    fn from_snapshot_rejects_corrupted_payload_bytes() {
        let corrupted = brain_api::BrainSnapshot {
            architecture: brain_api::BrainArchitecture::Tabular,
            payload: vec![0xFF, 0xFF, 0xFF, 0xFF, 0xFF],
        };
        let result = TabularBrain::from_snapshot(&corrupted, 1, TabularConfig::default());
        assert!(matches!(result, Err(FromSnapshotError::Decode { .. })));
    }

    #[test]
    fn summarize_reports_real_learned_entries_and_per_action_stats() {
        let mut brain = TabularBrain::with_defaults(1);
        let action0 = ALL_ACTIONS[0];
        let action1 = ALL_ACTIONS[1];
        for i in 0..5 {
            let obs = observation_with_internal_0(i as f32 * 0.1);
            brain.learn(&Experience {
                observation: obs,
                action: ActionIntent { kind: action0 },
                reward: 10.0,
                next_observation: obs,
                next_action: None,
                terminal: true,
            });
        }
        brain.learn(&Experience {
            observation: observation_with_internal_0(0.9),
            action: ActionIntent { kind: action1 },
            reward: -3.0,
            next_observation: observation_with_internal_0(0.9),
            next_action: None,
            terminal: true,
        });

        let snapshot = brain.snapshot();
        let summary = TabularBrain::summarize(&snapshot).unwrap();

        assert_eq!(summary.architecture, brain_api::BrainArchitecture::Tabular);
        // Several of the `learn()` calls above discretize into the same
        // state bucket, so the exact count depends on the discretisation
        // scheme, not just call count — assert real entries exist, not
        // a brittle exact number this test doesn't actually care about.
        assert!(summary.learned_entries.unwrap() >= 2);
        let action0_stats = summary
            .per_action
            .iter()
            .find(|s| s.action_index == action_index(action0))
            .expect("action0 should have learned stats");
        assert!(action0_stats.max_abs > 0.0);
        let action1_stats = summary
            .per_action
            .iter()
            .find(|s| s.action_index == action_index(action1))
            .expect("action1 should have learned stats");
        assert!(action1_stats.max_abs > 0.0);
    }

    #[test]
    fn summarize_of_a_brand_new_brain_reports_zero_entries_not_a_crash() {
        let brain = TabularBrain::with_defaults(1);
        let snapshot = brain.snapshot();
        let summary = TabularBrain::summarize(&snapshot).unwrap();
        assert_eq!(summary.learned_entries, Some(0));
        assert!(summary.per_action.is_empty());
    }

    #[test]
    fn summarize_rejects_wrong_architecture_tag() {
        let wrong = brain_api::BrainSnapshot {
            architecture: brain_api::BrainArchitecture::Random,
            payload: vec![],
        };
        let result = TabularBrain::summarize(&wrong);
        assert!(matches!(
            result,
            Err(FromSnapshotError::WrongArchitecture {
                found: brain_api::BrainArchitecture::Random
            })
        ));
    }

    #[test]
    fn summarize_rejects_corrupted_payload_bytes() {
        let corrupted = brain_api::BrainSnapshot {
            architecture: brain_api::BrainArchitecture::Tabular,
            payload: vec![0xFF, 0xFF, 0xFF, 0xFF, 0xFF],
        };
        let result = TabularBrain::summarize(&corrupted);
        assert!(matches!(result, Err(FromSnapshotError::Decode { .. })));
    }

    #[test]
    fn an_empty_snapshot_restores_to_an_untrained_brain() {
        let brain = TabularBrain::with_defaults(1);
        let snapshot = brain.snapshot();
        let restored = TabularBrain::from_snapshot(&snapshot, 1, TabularConfig::default()).unwrap();
        assert_eq!(restored.q_table_len(), 0);
    }

    #[test]
    fn snapshot_bytes_are_deterministic_regardless_of_q_table_insertion_order() {
        // `q_values` is a HashMap — iteration order depends on its
        // hasher's per-instance random seed, not just its contents.
        // Two brains that learn the exact same entries in a different
        // order must still produce byte-identical snapshots, or
        // checkpoint output would silently depend on hash-map
        // iteration order (forbidden by this project's determinism
        // principle, SPEC-infrastructure.md §31).
        //
        // Each observation below varies a *different* internal index
        // (not just the magnitude of index 0), guaranteeing 10
        // genuinely distinct discretized states regardless of bucket
        // width — so this test isolates serialization order from
        // learning order. (A single shared state visited with
        // different experiences in a different sequence would
        // legitimately learn a different Q-value — that's correct
        // SARSA behavior, not a determinism bug, and is not what this
        // test is checking.)
        let mut forward = TabularBrain::with_defaults(1);
        let mut reversed = TabularBrain::with_defaults(1);
        let action = ALL_ACTIONS[0];
        let observations: Vec<Observation> = (0..senses::INTERNAL_LEN)
            .map(|i| {
                let mut internal = [0.0; senses::INTERNAL_LEN];
                internal[i] = 0.9;
                Observation::new(
                    internal,
                    [0.0; senses::VISUAL_LEN],
                    [0.0; senses::AUDITORY_LEN],
                    [0.0; senses::TACTILE_LEN],
                    [0.0; senses::SMELL_LEN],
                )
            })
            .collect();

        for (i, &obs) in observations.iter().enumerate() {
            forward.learn(&Experience {
                observation: obs,
                action: ActionIntent { kind: action },
                reward: i as f32,
                next_observation: obs,
                next_action: None,
                terminal: true,
            });
        }
        for (i, &obs) in observations.iter().enumerate().rev() {
            reversed.learn(&Experience {
                observation: obs,
                action: ActionIntent { kind: action },
                reward: i as f32,
                next_observation: obs,
                next_action: None,
                terminal: true,
            });
        }

        assert_eq!(
            forward.snapshot().payload,
            reversed.snapshot().payload,
            "snapshot bytes must not depend on the order entries were learned in"
        );
    }
}
