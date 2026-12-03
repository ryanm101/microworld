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
    /// SARSA(λ)'s lambda — how far a single `learn()` call's TD error
    /// reaches *backward* into earlier, already-decaying eligibility
    /// traces versus staying confined to the one `(state, action)` pair
    /// that was just acted on.
    ///
    /// `0.0` (the default) makes every trace vanish at the end of the
    /// same `learn()` call it was set in (`discount_factor * 0.0 ==
    /// 0.0`), which collapses this entire mechanism back to exactly
    /// today's plain one-step SARSA — see
    /// `lambda_zero_reproduces_one_step_sarsa_bit_for_bit` for the
    /// backward-compatibility proof every existing `docs/experiments/`
    /// report was calibrated against. `1.0` is the other extreme
    /// (Monte-Carlo-style full backward credit assignment within an
    /// episode, no decay at all). See `docs/mechanics/brain.md` for why
    /// a nonzero value matters for multi-step, zero-intermediate-reward
    /// action chains (tool-assisted hunting, vocalisation, fire-starting)
    /// and which crates actually use a nonzero value.
    pub lambda: f32,
    /// Once the eligibility-trace table holds this many `(state,
    /// action)` entries, setting a new one evicts whichever trace entry
    /// was least recently written — the exact same deterministic
    /// least-recently-written discipline as `max_q_table_entries`
    /// above, applied to a second, independent table (see
    /// `TabularBrain`'s `traces`/`trace_last_written_at`/
    /// `trace_write_order` fields).
    ///
    /// Deliberately *not* the same numeric value as
    /// `max_q_table_entries`: a trace only needs to stay alive for the
    /// length of the credit-assignment chain within one episode (traces
    /// are cleared entirely at every terminal transition, and decay
    /// geometrically by `discount_factor * lambda` every single
    /// `learn()` call even before that) — nowhere near the Q-table's
    /// whole-lifetime capacity. The motivating multi-step mechanics this
    /// was built for (tool-assisted hunting, vocalisation/communication,
    /// fire-starting) are 3-4 step setup chains; 50 is already generous
    /// headroom for overlapping/retried attempts within a single
    /// episode, not a tight fit. Mirroring the Q-table's full
    /// `max_q_table_entries` cap here would double this crate's
    /// documented ESP32-S3 PSRAM footprint for no real benefit — see
    /// `founder_population_worst_case_fits_the_esp32_s3_psram_budget_with_headroom`
    /// for the test that checks the combined (Q-table + trace-table)
    /// total still fits with real headroom to spare.
    pub max_trace_entries: usize,
}

impl Default for TabularConfig {
    fn default() -> Self {
        Self {
            learning_rate: 0.1,
            discount_factor: 0.9,
            exploration_rate: 0.1,
            buckets_per_dimension: 5,
            max_q_table_entries: 500,
            lambda: 0.0,
            max_trace_entries: 50,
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
    /// SARSA(λ) eligibility traces, keyed the same way as `q_values`.
    /// Not persisted by `snapshot()`/`from_snapshot()`: a trace is a
    /// live, in-episode credit-assignment signal, not learned long-term
    /// knowledge, and it's already guaranteed to be empty at every
    /// terminal transition (see `learn()`) — restoring mid-episode
    /// trace state across a process restart wouldn't be meaningful
    /// even if it were captured, since the exploration RNG that
    /// produced it isn't restored either (see `from_snapshot`'s doc
    /// comment for that same, pre-existing scope limit).
    traces: HashMap<QKey, f32>,
    /// Same role as `last_written_at`, for `traces` — see
    /// `max_trace_entries`'s doc comment for why this table has its
    /// own, independent bound instead of sharing `max_q_table_entries`.
    trace_last_written_at: HashMap<QKey, u64>,
    /// Same role as `write_order`, for `traces`.
    trace_write_order: BTreeSet<(u64, QKey)>,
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
            traces: HashMap::new(),
            trace_last_written_at: HashMap::new(),
            trace_write_order: BTreeSet::new(),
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

    /// Current eligibility-trace entry count — mirrors `q_table_len`,
    /// for the trace table's own, independent bound
    /// (`max_trace_entries`).
    pub fn trace_table_len(&self) -> usize {
        self.traces.len()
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

    /// Mirrors `record_write`, for the trace table.
    fn record_trace_write(&mut self, key: QKey, clock: u64) {
        if let Some(&old_clock) = self.trace_last_written_at.get(&key) {
            self.trace_write_order.remove(&(old_clock, key));
        }
        self.trace_last_written_at.insert(key, clock);
        self.trace_write_order.insert((clock, key));
    }

    /// Mirrors `evict_least_recently_written_if_over_capacity`, for the
    /// trace table, bounded by `max_trace_entries` rather than
    /// `max_q_table_entries` — see that field's doc comment for why
    /// they're deliberately different numbers.
    fn evict_least_recently_written_trace_if_over_capacity(&mut self) {
        while self.traces.len() > self.config.max_trace_entries {
            let Some(&(clock, lru_key)) = self.trace_write_order.iter().next() else {
                break;
            };
            self.traces.remove(&lru_key);
            self.trace_last_written_at.remove(&lru_key);
            self.trace_write_order.remove(&(clock, lru_key));
        }
    }

    /// Sets `key`'s eligibility trace to exactly `value` — a
    /// *replacing* trace, not an accumulating one: revisiting the same
    /// `(state, action)` pair resets its eligibility rather than adding
    /// to it. Under this crate's coarse discretisation the same bucket
    /// is often revisited many times in quick succession (an
    /// individual sitting still, or oscillating between two adjacent
    /// buckets); an accumulating trace would let those revisits
    /// compound a single bucket's eligibility past 1.0, amplifying its
    /// share of a later TD error far beyond any other step in the
    /// chain for no principled reason. Replacing keeps every live trace
    /// capped at exactly 1.0 regardless of revisit count. See
    /// `docs/mechanics/brain.md`.
    fn set_trace(&mut self, key: QKey, value: f32) {
        self.traces.insert(key, value);
        self.clock += 1;
        let clock = self.clock;
        self.record_trace_write(key, clock);
        self.evict_least_recently_written_trace_if_over_capacity();
    }

    /// Decays every live trace by `discount_factor * lambda`, pruning
    /// any that reach exactly `0.0` so the trace table doesn't carry
    /// dead weight around forever (relevant at `lambda == 0.0`
    /// specifically: every trace is set then immediately zeroed within
    /// the same `learn()` call, so without this the table would never
    /// shrink back down on its own).
    fn decay_traces(&mut self) {
        let decay = self.config.discount_factor * self.config.lambda;
        let zeroed: Vec<QKey> = self
            .traces
            .iter_mut()
            .filter_map(|(&key, value)| {
                *value *= decay;
                if *value == 0.0 {
                    Some(key)
                } else {
                    None
                }
            })
            .collect();
        for key in zeroed {
            self.traces.remove(&key);
            if let Some(clock) = self.trace_last_written_at.remove(&key) {
                self.trace_write_order.remove(&(clock, key));
            }
        }
    }

    /// Wipes every live trace — called on every terminal transition
    /// (episode boundary), since nothing learned in the *next* episode
    /// should inherit eligibility carried over from this one.
    fn clear_traces(&mut self) {
        self.traces.clear();
        self.trace_last_written_at.clear();
        self.trace_write_order.clear();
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

        // SARSA(λ): visiting (s,a) sets its eligibility trace, then the
        // TD error computed from *this* transition alone (identical to
        // today's one-step formula) is broadcast to every (state,
        // action) pair with a nonzero trace, not just `key` — see
        // `set_trace`'s doc comment for why this is a replacing, not
        // accumulating, trace, and `docs/mechanics/brain.md` for why
        // this is what lets a terminal step's reward strengthen earlier
        // steps of a multi-step chain in a single `learn()` call.
        self.set_trace(key, 1.0);

        let td_error =
            experience.reward + self.config.discount_factor * next_value - current_q;

        // Sorted application order keeps this deterministic regardless
        // of `traces`' HashMap iteration order — mirrors `snapshot()`'s
        // own sort-before-serializing discipline. Each entry's update
        // depends only on its own prior Q-value and the shared scalar
        // `td_error`, never on another entry's update, so this ordering
        // doesn't change the *result* for any individual key, only
        // makes which key gets evicted first (under capacity pressure,
        // within this one call) deterministic too.
        let mut traced_keys: Vec<QKey> = self.traces.keys().copied().collect();
        traced_keys.sort();
        for traced_key in traced_keys {
            let trace_value = *self.traces.get(&traced_key).unwrap_or(&0.0);
            if trace_value == 0.0 {
                continue;
            }
            let updated_q =
                self.q_value_at(traced_key) + self.config.learning_rate * td_error * trace_value;
            self.q_values.insert(traced_key, updated_q);
            self.clock += 1;
            let clock = self.clock;
            self.record_write(traced_key, clock);
            self.evict_least_recently_written_if_over_capacity();
        }

        // Vanish every trace by discount_factor * lambda. At
        // lambda=0.0 this zeroes (and `decay_traces` then prunes) every
        // trace immediately after this one use, which is exactly what
        // makes the whole mechanism collapse back to today's plain
        // one-step SARSA — see
        // `lambda_zero_reproduces_one_step_sarsa_bit_for_bit`.
        self.decay_traces();

        // An episode boundary severs credit assignment: nothing
        // learned in the *next* episode should inherit eligibility
        // carried over from this one.
        if experience.terminal {
            self.clear_traces();
        }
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

/// Worst-case byte footprint of one individual's eligibility-trace
/// table (`traces`/`trace_last_written_at`/`trace_write_order`) at
/// `entries` capacity. Traces store an `f32` per `(state, action)` key
/// exactly like `q_values` does, and are backed by the same
/// three-structures-per-entry shape (a value, a last-written tick, and
/// a write-order entry) — so the byte formula is identical to
/// `worst_case_q_table_bytes`; kept as its own named function so a
/// memory-budget caller summing the *combined* per-individual total
/// (Q-table + trace table, see
/// `founder_population_worst_case_fits_the_esp32_s3_psram_budget_with_headroom`)
/// doesn't have to know that detail to call it correctly with
/// `TabularConfig::max_trace_entries` instead of `max_q_table_entries`.
pub fn worst_case_trace_table_bytes(entries: usize, usize_bytes: usize) -> usize {
    worst_case_q_table_bytes(entries, usize_bytes)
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
                ..TabularConfig::default()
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
                ..TabularConfig::default()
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
                ..TabularConfig::default()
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
        // The real per-individual worst case is the Q-table *and* the
        // trace table together — both are allocated by every
        // `TabularBrain`, not just the Q-table alone.
        let worst_case_bytes = worst_case_q_table_bytes(
            TabularConfig::default().max_q_table_entries,
            std::mem::size_of::<usize>(),
        ) + worst_case_trace_table_bytes(
            TabularConfig::default().max_trace_entries,
            std::mem::size_of::<usize>(),
        );

        // One individual's Q-table and trace table combined must stay
        // well under 1 MiB, to leave real headroom for everything else
        // sharing the ESP32-S3's 8 MiB of PSRAM (geography/ecology/
        // other individuals/network buffers/consensus log) — not just
        // "doesn't crash on a desktop".
        assert!(
            worst_case_bytes < 1024 * 1024,
            "default max_q_table_entries={}/max_trace_entries={} has a combined worst-case \
             footprint of {} bytes (>1 MiB) for a single individual",
            TabularConfig::default().max_q_table_entries,
            TabularConfig::default().max_trace_entries,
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
    /// fits": the whole founder population's Q-tables (now, also
    /// including each individual's trace table — see
    /// `TabularConfig::max_trace_entries`'s doc comment for why it's a
    /// much smaller, independent cap rather than doubling this budget
    /// outright) must stay under half of PSRAM, leaving the other half
    /// for everything else sharing it and for future population
    /// growth. See `docs/hardware/flash-and-memory-budget.md`.
    #[test]
    fn founder_population_worst_case_fits_the_esp32_s3_psram_budget_with_headroom() {
        const FOUNDERS_PER_REGION: usize = 20; // region-node's own constant; kept in sync manually, there's no shared crate to import it from here
        const ESP32_S3_PSRAM_BYTES: usize = 8 * 1024 * 1024;
        const USIZE_BYTES_ON_ESP32: usize = 4; // Xtensa is a 32-bit target
        const HEADROOM_BUDGET_BYTES: usize = ESP32_S3_PSRAM_BYTES / 2;

        let per_individual = worst_case_q_table_bytes(
            TabularConfig::default().max_q_table_entries,
            USIZE_BYTES_ON_ESP32,
        ) + worst_case_trace_table_bytes(
            TabularConfig::default().max_trace_entries,
            USIZE_BYTES_ON_ESP32,
        );
        let population_total = per_individual * FOUNDERS_PER_REGION;

        assert!(
            population_total < HEADROOM_BUDGET_BYTES,
            "{FOUNDERS_PER_REGION} founders x ({} Q-table entries + {} trace entries) each = \
             {:.2} MiB of worst-case memory -- must stay under {:.0} MiB (half of the \
             ESP32-S3's {} MiB PSRAM) to leave real headroom for geography/consensus \
             log/network buffers/population growth, not just barely avoid an \
             immediate crash -- lower max_q_table_entries/max_trace_entries, lower \
             founder/population count, or both",
            TabularConfig::default().max_q_table_entries,
            TabularConfig::default().max_trace_entries,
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

    /// The backward-compatibility proof `lambda`'s `0.0` default needs:
    /// every existing `docs/experiments/` report was calibrated against
    /// plain one-step SARSA, so `lambda = 0.0` must reproduce it
    /// exactly, not approximately. This builds a from-scratch reference
    /// implementation of *only* the pre-SARSA(λ) formula (a plain
    /// `HashMap`, no eligibility traces, no eviction) and replays the
    /// identical sequence of `learn()` calls through both it and a real
    /// `TabularBrain` at the default `lambda = 0.0` — including a
    /// revisit of an already-learned `(state, action)` pair, a terminal
    /// transition, and a fresh key learned *after* that terminal
    /// transition (to prove trace-clearing at episode boundaries has no
    /// observable effect on Q-values when lambda is 0.0). Every single
    /// visited key must match bit-for-bit (`assert_eq!` on `f32`, not
    /// an epsilon comparison), and the two tables must hold the exact
    /// same number of entries.
    #[test]
    fn lambda_zero_reproduces_one_step_sarsa_bit_for_bit() {
        let config = TabularConfig {
            learning_rate: 0.3,
            discount_factor: 0.8,
            exploration_rate: 0.0,
            buckets_per_dimension: 5,
            max_q_table_entries: 100,
            ..TabularConfig::default() // lambda: 0.0, the field under test
        };
        assert_eq!(config.lambda, 0.0, "this test only proves anything at lambda=0.0");
        let mut brain = TabularBrain::new(1, config.clone());

        // A from-scratch oracle for *only* the pre-existing formula:
        // Q(s,a) <- Q(s,a) + alpha * (reward + gamma*Q(s',a') - Q(s,a)),
        // with Q(s',a') forced to 0.0 when terminal. No traces, no
        // eviction -- deliberately not sharing any code path with
        // `TabularBrain::learn` beyond `discretize`/`action_index`
        // (the discretisation scheme itself is unchanged by this
        // feature and is not what's under test here).
        let mut reference: HashMap<QKey, f32> = HashMap::new();
        // Mirrors `Experience`'s own shape (6 fields) plus the 2 extra
        // threading parameters a bare oracle function needs instead of
        // a method on `self` -- a struct wrapper would add noise for a
        // single-test helper.
        #[allow(clippy::too_many_arguments)]
        fn reference_step(
            reference: &mut HashMap<QKey, f32>,
            config: &TabularConfig,
            obs: Observation,
            action: motor::ActionKind,
            reward: f32,
            next_obs: Observation,
            next_action: Option<motor::ActionKind>,
            terminal: bool,
        ) {
            let key = (discretize(&obs, config.buckets_per_dimension), action_index(action));
            let current = *reference.get(&key).unwrap_or(&0.0);
            let next_value = if terminal {
                0.0
            } else {
                match next_action {
                    Some(na) => {
                        let nk = (
                            discretize(&next_obs, config.buckets_per_dimension),
                            action_index(na),
                        );
                        *reference.get(&nk).unwrap_or(&0.0)
                    }
                    None => 0.0,
                }
            };
            let updated = current
                + config.learning_rate * (reward + config.discount_factor * next_value - current);
            reference.insert(key, updated);
        }

        let obs_a = observation_with_internal_0(-0.8);
        let obs_b = observation_with_internal_0(-0.4);
        let obs_c = observation_with_internal_0(0.0);
        let obs_d = observation_with_internal_0(0.4);
        let a0 = ALL_ACTIONS[0];
        let a1 = ALL_ACTIONS[1];
        let a2 = ALL_ACTIONS[2];

        let steps: [(Observation, motor::ActionKind, f32, Observation, Option<motor::ActionKind>, bool); 5] = [
            (obs_a, a0, 5.0, obs_b, Some(a1), false),
            (obs_b, a1, 0.0, obs_c, Some(a2), false),
            (obs_a, a0, 3.0, obs_d, Some(a0), false), // revisit (obs_a, a0)
            (obs_c, a2, 10.0, obs_c, None, true),      // terminal
            (obs_d, a0, 1.0, obs_d, None, false),      // learned after the terminal boundary
        ];

        for (obs, action, reward, next_obs, next_action, terminal) in steps {
            brain.learn(&Experience {
                observation: obs,
                action: ActionIntent { kind: action },
                reward,
                next_observation: next_obs,
                next_action: next_action.map(|kind| ActionIntent { kind }),
                terminal,
            });
            reference_step(&mut reference, &config, obs, action, reward, next_obs, next_action, terminal);
        }

        assert_eq!(
            brain.q_table_len(),
            reference.len(),
            "lambda=0.0 must not learn any (state, action) pair the pre-SARSA(lambda) \
             formula wouldn't also have learned"
        );
        for (&key, &expected) in &reference {
            let (StateKey(state_arr), action_idx) = key;
            // Reconstruct an Observation that discretises back to this
            // exact key by exploiting that every probe observation this
            // test used only ever varies internal[0] -- read the stored
            // bucket back into that same slot, scaled back from bucket
            // units, which `discretize` will re-round to the same i8.
            // (Every other channel was always all-zero in this test, so
            // `observation_with_internal_0` alone reproduces the full
            // observation -- no need to touch `Observation`'s other,
            // private fields.)
            let value = state_arr[0] as f32 / config.buckets_per_dimension as f32;
            let observation = observation_with_internal_0(value);
            assert_eq!(
                brain.q_value(&observation, ALL_ACTIONS[action_idx]),
                expected,
                "lambda=0.0 must match the plain one-step SARSA oracle bit-for-bit for key {key:?}"
            );
        }
    }

    /// The contrast this feature exists for: a 3-step chain of
    /// zero-reward transitions followed by one terminal, real-reward
    /// step. At `lambda = 0.0` (today's behavior) that terminal reward
    /// can only ever update the terminal step's own `(state, action)`
    /// pair in this one `learn()` call -- the three earlier steps stay
    /// at exactly `0.0`. At `lambda > 0.0`, the exact same single
    /// `learn()` call also measurably strengthens all three earlier
    /// steps, because their eligibility traces (set then only
    /// partially decayed across the three zero-reward calls) are still
    /// nonzero when the terminal step's TD error is computed and
    /// broadcast.
    #[test]
    fn lambda_greater_than_zero_strengthens_earlier_steps_of_a_chain_in_one_learning_pass() {
        let run_chain = |lambda: f32| -> TabularBrain {
            let mut brain = TabularBrain::new(
                1,
                TabularConfig {
                    learning_rate: 0.5,
                    discount_factor: 0.9,
                    exploration_rate: 0.0,
                    buckets_per_dimension: 5,
                    max_q_table_entries: 100,
                    lambda,
                    max_trace_entries: 50,
                },
            );
            let action = ALL_ACTIONS[0];
            let obs1 = observation_with_internal_0(-0.8);
            let obs2 = observation_with_internal_0(-0.4);
            let obs3 = observation_with_internal_0(0.0);
            let obs4 = observation_with_internal_0(0.4);

            brain.learn(&Experience {
                observation: obs1,
                action: ActionIntent { kind: action },
                reward: 0.0,
                next_observation: obs2,
                next_action: Some(ActionIntent { kind: action }),
                terminal: false,
            });
            brain.learn(&Experience {
                observation: obs2,
                action: ActionIntent { kind: action },
                reward: 0.0,
                next_observation: obs3,
                next_action: Some(ActionIntent { kind: action }),
                terminal: false,
            });
            brain.learn(&Experience {
                observation: obs3,
                action: ActionIntent { kind: action },
                reward: 0.0,
                next_observation: obs4,
                next_action: Some(ActionIntent { kind: action }),
                terminal: false,
            });
            brain.learn(&Experience {
                observation: obs4,
                action: ActionIntent { kind: action },
                reward: 100.0,
                next_observation: obs4,
                next_action: None,
                terminal: true,
            });
            brain
        };

        let action = ALL_ACTIONS[0];
        let obs1 = observation_with_internal_0(-0.8);
        let obs2 = observation_with_internal_0(-0.4);
        let obs3 = observation_with_internal_0(0.0);
        let obs4 = observation_with_internal_0(0.4);

        // Contrast case: lambda=0.0, today's behavior. The chain's
        // earlier steps never move off their default -- one-step SARSA
        // cannot reach back into them within a single learning pass.
        let flat = run_chain(0.0);
        assert_eq!(flat.q_value(&obs1, action), 0.0);
        assert_eq!(flat.q_value(&obs2, action), 0.0);
        assert_eq!(flat.q_value(&obs3, action), 0.0);
        assert_eq!(flat.q_value(&obs4, action), 50.0); // 0.0 + 0.5*(100.0 + 0.9*0.0 - 0.0)

        // SARSA(lambda) case: the exact same chain, lambda=0.8. Every
        // earlier step is measurably strengthened by the one terminal
        // reward, in this one learning pass -- and the strength decays
        // with distance from the terminal step, as expected of a
        // geometrically-decaying eligibility trace.
        let traced = run_chain(0.8);
        let q1 = traced.q_value(&obs1, action);
        let q2 = traced.q_value(&obs2, action);
        let q3 = traced.q_value(&obs3, action);
        let q4 = traced.q_value(&obs4, action);
        assert!(q1 > 0.0, "earliest step must be measurably strengthened, got {q1}");
        assert!(q2 > 0.0, "second step must be measurably strengthened, got {q2}");
        assert!(q3 > 0.0, "third step must be measurably strengthened, got {q3}");
        assert!(
            q1 < q2 && q2 < q3 && q3 < q4,
            "credit should decay with distance from the terminal step: {q1}, {q2}, {q3}, {q4}"
        );
        // decay = gamma*lambda = 0.9*0.8 = 0.72; each earlier step's
        // trace has decayed one extra time relative to the step after
        // it by the time the terminal TD error (100.0) is broadcast.
        let decay = 0.9_f32 * 0.8;
        let expected_q4 = 0.5 * 100.0;
        let expected_q3 = 0.5 * 100.0 * decay;
        let expected_q2 = 0.5 * 100.0 * decay * decay;
        let expected_q1 = 0.5 * 100.0 * decay * decay * decay;
        let epsilon = 1e-3;
        assert!((q4 - expected_q4).abs() < epsilon, "q4={q4}, expected {expected_q4}");
        assert!((q3 - expected_q3).abs() < epsilon, "q3={q3}, expected {expected_q3}");
        assert!((q2 - expected_q2).abs() < epsilon, "q2={q2}, expected {expected_q2}");
        assert!((q1 - expected_q1).abs() < epsilon, "q1={q1}, expected {expected_q1}");
    }

    #[test]
    fn trace_table_never_exceeds_its_configured_capacity_under_sustained_chain_growth() {
        let mut brain = TabularBrain::new(
            1,
            TabularConfig {
                lambda: 0.99, // close to 1 so traces barely decay, maximizing pressure on the cap
                discount_factor: 0.99,
                max_trace_entries: 10,
                max_q_table_entries: 1000,
                ..TabularConfig::default()
            },
        );
        for i in 0..500 {
            // Never terminal, so the cap -- not episode-boundary
            // clearing -- is what has to bound this table's growth.
            let obs = observation_with_internal_0((i as f32 / 10.0) % 1.0 - 0.5);
            brain.learn(&Experience {
                observation: obs,
                action: ActionIntent { kind: ALL_ACTIONS[0] },
                reward: 0.0,
                next_observation: obs,
                next_action: Some(ActionIntent { kind: ALL_ACTIONS[0] }),
                terminal: false,
            });
            assert!(
                brain.trace_table_len() <= 10,
                "trace table grew to {} entries, exceeding max_trace_entries=10",
                brain.trace_table_len()
            );
        }
    }

    #[test]
    fn terminal_transition_clears_eligibility_traces_so_the_next_episode_starts_clean() {
        let mut brain = TabularBrain::new(
            1,
            TabularConfig {
                lambda: 0.9,
                learning_rate: 0.5,
                discount_factor: 0.9,
                exploration_rate: 0.0,
                ..TabularConfig::default()
            },
        );
        let obs1 = observation_with_internal_0(-0.8);
        let obs2 = observation_with_internal_0(-0.4);
        let action = ALL_ACTIONS[0];

        // Step 1 of an episode that ends (terminal) before any reward
        // teaches obs1 anything.
        brain.learn(&Experience {
            observation: obs1,
            action: ActionIntent { kind: action },
            reward: 0.0,
            next_observation: obs2,
            next_action: Some(ActionIntent { kind: action }),
            terminal: false,
        });
        assert_eq!(brain.trace_table_len(), 1);

        brain.learn(&Experience {
            observation: obs2,
            action: ActionIntent { kind: action },
            reward: 0.0,
            next_observation: obs2,
            next_action: None,
            terminal: true,
        });
        assert_eq!(
            brain.trace_table_len(),
            0,
            "a terminal transition must wipe every live trace"
        );

        // A brand new episode's first big reward must not reach back
        // into obs1's Q-value -- that trace belonged to the episode
        // that just ended.
        brain.learn(&Experience {
            observation: obs2,
            action: ActionIntent { kind: action },
            reward: 100.0,
            next_observation: obs2,
            next_action: None,
            terminal: true,
        });
        assert_eq!(
            brain.q_value(&obs1, action),
            0.0,
            "a trace from a finished episode must not let a new episode's reward bleed \
             backward into it"
        );
    }
}
