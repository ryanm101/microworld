//! Task D5.1: population self-naming — `SPEC-discovery-and-chronicle.md`
//! Success Criterion 7. A population's default `"Region N Population"`
//! label is replaced by a self-chosen name only once a measurable
//! population-level communication-complexity threshold, sustained over
//! its own rolling window, is crossed — never by picking from an
//! English word list or template (per the spec's Boundaries, "invent an
//! English-language name for a population from a word list or
//! template... a self-chosen name must be derived from the
//! population's own emergent signal usage").
//!
//! ## Why this takes plain `u8` signal indices, not `communication::SignalId`
//!
//! Checked directly, the same way D3.1's and D4.1's module docs already
//! argue their own "no new dependency" claims (see `events.rs`'s
//! "Sustainable-harvest detection" section and `era.rs`'s "Why
//! `(energy_amount, used_tool)` facts" section): `communication::SignalId`
//! (`crates/communication/src/signal.rs`) is `pub struct SignalId(pub u8)`
//! — a single-field newtype with no behavior of its own beyond being an
//! index. Depending on `communication` itself, though, would pull in
//! that crate's own real dependencies transitively (`signal.rs` alone
//! imports `motor::LocalPosition`) for a type this file could carry as
//! a bare `u8` with zero loss of the information this task actually
//! needs (which numeric signal index was used, and how often). A caller
//! that already perceived a `VocalSignal`/tracked a `SignalId` — e.g.
//! the same caller `events.rs`'s `IndividualSnapshot` documents as
//! already knowing `strongest_signal_outcome_strength` from its own
//! `communication::observe_signal_outcome`/`AssociativeMemory` call —
//! already has the concrete `SignalId.0` value in hand and can hand
//! this module that plain `u8`, never the richer type. So this task
//! gains zero new dependency: `crates/chronicle/Cargo.toml` and
//! `lib.rs`'s architectural tests are unchanged by this file, which is
//! itself mechanical evidence the claim holds (same pattern D3.1/D4.1
//! used to demonstrate their own equivalent claims).
//!
//! ## Threshold mechanism: a rolling window, same shape as `era.rs`
//!
//! [`SelfNamingWindow`] deliberately reuses the *shape* of `era.rs`'s
//! [`crate::era::ResourceUsageWindow`] — a fixed-capacity ring buffer
//! (`VecDeque`) over the last N real facts, oldest evicted first, with
//! no tick parameter anywhere in this file — per the task's explicit
//! "same mechanism as era classification — no separate dwell-time
//! concept" instruction. A [`SignalAssociationFact`] is one real,
//! already-observed fact: individual `I` learned (crossed
//! `events::SIGNAL_OUTCOME_CONFIDENCE_THRESHOLD` on) an association for
//! signal `S` — exactly the same confidence-threshold-crossing event
//! `events.rs`'s `Event::SignalOutcomeAssociationLearned` already
//! detects, just carrying the one extra fact (*which* signal) that
//! event's own current fields don't yet record. The window's threshold
//! check ([`SelfNamingWindow::crosses_self_naming_threshold`]) is a pure
//! function of the window's current contents, never of elapsed ticks —
//! identical composition always classifies identically, matching
//! `era.rs`'s own "identical composition at tick 10 and tick 10,000
//! classifies identically" guarantee.
//!
//! The task's own example phrasing — "a minimum count of distinct
//! signal→outcome associations independently learned by multiple
//! individuals" — names two distinct conditions, both enforced here
//! rather than collapsed into one number: enough *distinct*
//! `(individual, signal)` associations
//! ([`SELF_NAMING_DISTINCT_ASSOCIATION_THRESHOLD`]), earned by enough
//! *distinct individuals* ([`SELF_NAMING_MINIMUM_INDEPENDENT_INDIVIDUALS`]).
//! Without the second condition, one prolific individual learning many
//! signals alone could cross a single combined count — which would not
//! be "independently learned by multiple individuals" at all. Both
//! constants are **placeholders, not calibrated** against real measured
//! distributions — same status as every other threshold this crate
//! defines (`SIGNAL_OUTCOME_CONFIDENCE_THRESHOLD`,
//! `SUSTAINABLE_HARVEST_VISIT_THRESHOLD`, `ERA_WINDOW_CAPACITY`,
//! `REGULAR_TOOL_USE_FRACTION_THRESHOLD`) and the same status
//! `SPEC-discovery-and-chronicle.md`'s Open Questions section explicitly
//! flags as pending a calibration pass.
//!
//! ## Name derivation: purely mechanical, never a word list
//!
//! [`SelfNamingWindow::derive_self_chosen_name`] builds a name from
//! nothing but the window's own recorded `u8` signal indices: it counts
//! how often each signal index appears in the window, sorts by
//! frequency (ties broken by signal index, for determinism), and
//! concatenates the top
//! [`SELF_CHOSEN_NAME_SIGNAL_COUNT`] most-used indices into a short code
//! (`"S<id>"` segments joined by `"-"`, e.g. `"S3-S7-S1"` for a
//! population whose most-used signals were indices 3, 7, and 1, in that
//! order of frequency) via `format!` on the numeric index alone — no
//! lookup table, no English word, no template string with a blank to
//! fill in. This is deterministic given the same window contents (same
//! test discipline as `era`/`character`), and differs whenever the
//! underlying signal-frequency distribution differs, which is exactly
//! what makes two populations with different `SignalRepertoire` usage
//! patterns produce distinguishable names (see this file's tests).
//!
//! ## "No English word list" proof: why it's structurally sufficient here
//!
//! Per the task's own suggested simplest-honest-proof option: this
//! file's only two name-constructing functions —
//! `signal_frequencies` (the frequency reduction) and
//! `derive_self_chosen_name` (the string-building step) — take no
//! input narrower or richer than the `u8` signal indices already
//! recorded in the window, and their only output construction is
//! `format!("S{}", signal_id)` plus `"-".join(..)` — numeric-to-string
//! conversion, never a word, never an index into any `[&str; N]`-shaped
//! table. The tests below make this a mechanical check rather than a
//! prose claim, scoped specifically to *those two functions'* own
//! extracted source text (not the whole file — the whole file also
//! contains ordinary assert/doc prose, e.g. this very module doc and
//! panic messages like "capacity must be positive," which legitimately
//! use English words without being part of what the acceptance
//! criterion means by "the naming path"; a whole-file scan would
//! conflate the two). Each scoped literal is checked for the longest
//! run of alphabetic characters it contains; both functions' only
//! alphabetic literal content is the single-letter `"S"` signal-code
//! prefix — never a multi-letter word, and never an array/list of
//! them. `PopulationLabel::render`'s separate `"Region {} Population"`
//! default-label template (outside both scanned functions entirely) is
//! the literal text `SPEC-discovery-and-chronicle.md` and this crate's
//! own `tasks/todo-discovery-and-chronicle.md` already specify verbatim
//! as the thing a self-chosen name *replaces*, not a name this file
//! invents — it is structurally outside the naming-derivation path
//! these tests scan, which is exactly the point: the two concepts
//! (default template text vs. mechanically-derived name) never share
//! a code path, so excluding one from this check does not weaken the
//! claim about the other.

use std::collections::{HashMap, HashSet, VecDeque};

use identifiers::{IndividualId, RegionId};

/// Number of most-recent [`SignalAssociationFact`]s
/// [`SelfNamingWindow`] remembers at once. **Placeholder, not
/// calibrated** — see this file's module doc. Same shape-only
/// justification as `era.rs`'s `ERA_WINDOW_CAPACITY`: large enough that
/// a handful of new associations can't instantly swing the derived
/// name, small enough to still reflect genuinely recent population
/// behavior rather than its entire lifetime history.
pub const SELF_NAMING_WINDOW_CAPACITY: usize = 50;

/// Minimum number of *distinct* `(individual, signal)` associations
/// that must be present in the window before a population may replace
/// its default label. **Placeholder, not calibrated** — see this
/// file's module doc.
pub const SELF_NAMING_DISTINCT_ASSOCIATION_THRESHOLD: usize = 5;

/// Minimum number of *distinct individuals* that must have contributed
/// at least one association to the window — the mechanical form of the
/// task's "independently learned by multiple individuals" requirement.
/// **Placeholder, not calibrated** — see this file's module doc.
/// Chosen only for its shape: `1` would permit a single prolific
/// individual to earn the whole population a name alone, which is not
/// "multiple individuals"; `2` is the smallest count that is.
pub const SELF_NAMING_MINIMUM_INDEPENDENT_INDIVIDUALS: usize = 2;

/// How many of the window's most-used signal indices are concatenated
/// into a derived self-chosen name. **Placeholder, not calibrated** —
/// see this file's module doc.
pub const SELF_CHOSEN_NAME_SIGNAL_COUNT: usize = 3;

/// One real, already-observed fact: `individual` learned a signal/
/// outcome association for signal index `signal_id`, at a strength that
/// already crossed `events::SIGNAL_OUTCOME_CONFIDENCE_THRESHOLD` — see
/// this file's module doc for why `signal_id` is a bare `u8` rather
/// than `communication::SignalId`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SignalAssociationFact {
    pub individual: IndividualId,
    pub signal_id: u8,
}

/// Configuration for one [`SelfNamingWindow`] — mirrors `era.rs`'s
/// `EraWindowConfig`/`ResourceUsageWindow` pairing for the identical
/// reason: a bounded accumulator's capacity is a real, documented
/// choice, not a magic number buried in a constructor call.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SelfNamingWindowConfig {
    pub capacity: usize,
}

impl Default for SelfNamingWindowConfig {
    fn default() -> Self {
        Self {
            capacity: SELF_NAMING_WINDOW_CAPACITY,
        }
    }
}

/// Rolling window of a population's real, recent signal/outcome
/// association facts — see this file's module doc ("Threshold
/// mechanism") for why this is a fixed-capacity ring buffer with no
/// tick parameter, the same shape as `era.rs`'s `ResourceUsageWindow`.
/// Chronicle-owned bookkeeping only — never holds, nor mutates, any
/// simulation-state type.
#[derive(Debug, Clone)]
pub struct SelfNamingWindow {
    config: SelfNamingWindowConfig,
    facts: VecDeque<SignalAssociationFact>,
}

impl SelfNamingWindow {
    pub fn new(config: SelfNamingWindowConfig) -> Self {
        assert!(
            config.capacity > 0,
            "self-naming window capacity must be positive"
        );
        Self {
            config,
            facts: VecDeque::with_capacity(config.capacity),
        }
    }

    pub fn with_default_capacity() -> Self {
        Self::new(SelfNamingWindowConfig::default())
    }

    pub fn capacity(&self) -> usize {
        self.config.capacity
    }

    pub fn len(&self) -> usize {
        self.facts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.facts.is_empty()
    }

    /// Record one real association fact. If already at capacity, the
    /// oldest (first-recorded) fact is evicted first, deterministically
    /// — the same FIFO discipline `ResourceUsageWindow::record` and
    /// `EventLog::record` already use elsewhere in this crate.
    pub fn record(&mut self, fact: SignalAssociationFact) {
        if self.facts.len() >= self.config.capacity {
            self.facts.pop_front();
        }
        self.facts.push_back(fact);
    }

    /// Number of distinct `(individual, signal_id)` pairs currently in
    /// the window — the task's "distinct signal→outcome associations."
    pub fn distinct_association_count(&self) -> usize {
        self.facts
            .iter()
            .map(|fact| (fact.individual, fact.signal_id))
            .collect::<HashSet<_>>()
            .len()
    }

    /// Number of distinct individuals who have contributed at least one
    /// association to the window — the task's "independently learned by
    /// multiple individuals."
    pub fn distinct_individual_count(&self) -> usize {
        self.facts
            .iter()
            .map(|fact| fact.individual)
            .collect::<HashSet<_>>()
            .len()
    }

    /// Whether this window's current contents clear both halves of the
    /// self-naming threshold — see this file's module doc ("Threshold
    /// mechanism") for why both conditions are checked separately rather
    /// than collapsed into a single count. A pure function of the
    /// window's current contents only, never of elapsed ticks.
    pub fn crosses_self_naming_threshold(&self) -> bool {
        self.distinct_association_count() >= SELF_NAMING_DISTINCT_ASSOCIATION_THRESHOLD
            && self.distinct_individual_count() >= SELF_NAMING_MINIMUM_INDEPENDENT_INDIVIDUALS
    }

    /// How many times each signal index appears in the window, sorted
    /// most-frequent first, ties broken by ascending signal index for
    /// determinism (so two windows with the same multiset of facts
    /// always produce the same order, regardless of
    /// `HashMap` iteration order).
    fn signal_frequencies(&self) -> Vec<(u8, usize)> {
        let mut counts: HashMap<u8, usize> = HashMap::new();
        for fact in &self.facts {
            *counts.entry(fact.signal_id).or_insert(0) += 1;
        }
        let mut frequencies: Vec<(u8, usize)> = counts.into_iter().collect();
        frequencies.sort_by(|(id_a, count_a), (id_b, count_b)| {
            count_b.cmp(count_a).then(id_a.cmp(id_b))
        });
        frequencies
    }

    /// Mechanically derives a self-chosen name from nothing but this
    /// window's own recorded signal indices — see this file's module
    /// doc ("Name derivation") and ("'No English word list' proof") for
    /// the exact algorithm and why it is structurally free of any word
    /// list. Returns an empty string for an empty window (never called
    /// by [`population_label`] in that case, since an empty window
    /// cannot cross the threshold — see
    /// [`SelfNamingWindow::crosses_self_naming_threshold`] — but kept
    /// total rather than panicking, since a classifier/deriver has no
    /// business being the thing that crashes on an edge input).
    pub fn derive_self_chosen_name(&self) -> String {
        self.signal_frequencies()
            .into_iter()
            .take(SELF_CHOSEN_NAME_SIGNAL_COUNT)
            .map(|(signal_id, _count)| format!("S{}", signal_id))
            .collect::<Vec<_>>()
            .join("-")
    }
}

/// A population's current name label. Deliberately two structurally
/// distinct variants, per the task's design guidance, so that a
/// self-chosen name can never be confused with — or silently fall back
/// to — the default template: [`PopulationLabel::Default`] renders as
/// the pre-existing `"Region N Population"` text
/// `SPEC-discovery-and-chronicle.md` already specifies verbatim (not
/// this file's invention — see module doc); [`PopulationLabel::SelfChosen`]
/// carries exactly the `String` [`SelfNamingWindow::derive_self_chosen_name`]
/// produced, nothing more.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PopulationLabel {
    Default(RegionId),
    SelfChosen(String),
}

impl PopulationLabel {
    /// Renders this label as the text a digest/narration would actually
    /// show. The `"Region N Population"` text here is the literal
    /// default-label template the spec itself names — see this file's
    /// module doc for why its presence does not count against the "no
    /// English word list in the naming path" acceptance criterion (it
    /// is the fixed thing a self-chosen name *replaces*, not a chosen
    /// name).
    pub fn render(&self) -> String {
        match self {
            PopulationLabel::Default(region) => format!("Region {} Population", region.value()),
            PopulationLabel::SelfChosen(name) => name.clone(),
        }
    }
}

/// Decides a population's current [`PopulationLabel`] from its real
/// self-naming window: the default label unless/until
/// [`SelfNamingWindow::crosses_self_naming_threshold`] is true, in which
/// case the window's own mechanically-derived name. `region` is only
/// ever used for the default-label branch — a self-chosen name never
/// incorporates `RegionId` at all, since the task's naming mechanic is
/// about the population's own emergent signal usage, not its
/// infrastructure identity.
pub fn population_label(window: &SelfNamingWindow, region: RegionId) -> PopulationLabel {
    if window.crosses_self_naming_threshold() {
        PopulationLabel::SelfChosen(window.derive_self_chosen_name())
    } else {
        PopulationLabel::Default(region)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn individual(n: u64) -> IndividualId {
        IndividualId::new(n)
    }

    fn fact(individual: IndividualId, signal_id: u8) -> SignalAssociationFact {
        SignalAssociationFact {
            individual,
            signal_id,
        }
    }

    // --- Rolling window mechanics (same discipline as era.rs) ---

    #[test]
    fn a_fresh_window_is_empty_and_below_threshold() {
        let window = SelfNamingWindow::with_default_capacity();
        assert!(window.is_empty());
        assert_eq!(window.len(), 0);
        assert_eq!(window.distinct_association_count(), 0);
        assert_eq!(window.distinct_individual_count(), 0);
        assert!(!window.crosses_self_naming_threshold());
    }

    #[test]
    fn capacity_is_never_exceeded_under_sustained_recording() {
        let config = SelfNamingWindowConfig { capacity: 5 };
        let mut window = SelfNamingWindow::new(config);
        for n in 0..200u64 {
            window.record(fact(individual(n), (n % 8) as u8));
            assert!(
                window.len() <= config.capacity,
                "self-naming window exceeded its configured capacity at fact {n}"
            );
        }
        assert_eq!(window.len(), config.capacity);
    }

    #[test]
    fn eviction_is_deterministic_fifo_oldest_fact_goes_first() {
        let mut window = SelfNamingWindow::new(SelfNamingWindowConfig { capacity: 2 });
        window.record(fact(individual(1), 9)); // will be evicted
        window.record(fact(individual(2), 1));
        window.record(fact(individual(3), 2));
        // The evicted fact's individual/signal must not count anymore.
        assert_eq!(window.distinct_individual_count(), 2);
        assert_eq!(window.distinct_association_count(), 2);
    }

    // --- Acceptance criterion: below threshold keeps the default label ---

    #[test]
    fn below_threshold_keeps_the_default_label() {
        let mut window = SelfNamingWindow::with_default_capacity();
        // One fewer distinct individual than required.
        for signal_id in 0..SELF_NAMING_DISTINCT_ASSOCIATION_THRESHOLD as u8 {
            window.record(fact(individual(1), signal_id));
        }
        assert!(
            !window.crosses_self_naming_threshold(),
            "a single individual's associations alone must not cross the threshold"
        );
        let region = RegionId::new(3);
        assert_eq!(
            population_label(&window, region),
            PopulationLabel::Default(region)
        );
        assert_eq!(
            population_label(&window, region).render(),
            "Region 3 Population"
        );
    }

    #[test]
    fn an_empty_window_keeps_the_default_label() {
        let window = SelfNamingWindow::with_default_capacity();
        let region = RegionId::new(0);
        assert_eq!(
            population_label(&window, region),
            PopulationLabel::Default(region)
        );
    }

    #[test]
    fn crossing_both_halves_of_the_threshold_yields_a_self_chosen_label() {
        let mut window = SelfNamingWindow::with_default_capacity();
        // Enough distinct associations, contributed by enough distinct
        // individuals, with no two facts duplicating the same
        // (individual, signal) pair.
        for i in 0..SELF_NAMING_DISTINCT_ASSOCIATION_THRESHOLD as u64 {
            let distinct_individual = i % (SELF_NAMING_MINIMUM_INDEPENDENT_INDIVIDUALS as u64);
            window.record(fact(individual(distinct_individual), i as u8));
        }
        assert!(window.crosses_self_naming_threshold());
        let region = RegionId::new(5);
        match population_label(&window, region) {
            PopulationLabel::SelfChosen(name) => assert!(!name.is_empty()),
            PopulationLabel::Default(_) => panic!("expected a self-chosen label"),
        }
    }

    #[test]
    fn many_associations_from_a_single_individual_never_crosses_the_threshold_alone() {
        // The "independently learned by multiple individuals" half of
        // the threshold must hold even when the association-count half
        // is satisfied many times over by one prolific individual.
        let mut window = SelfNamingWindow::with_default_capacity();
        for signal_id in 0..50u8 {
            window.record(fact(individual(1), signal_id));
        }
        assert!(
            window.distinct_association_count() >= SELF_NAMING_DISTINCT_ASSOCIATION_THRESHOLD
        );
        assert_eq!(window.distinct_individual_count(), 1);
        assert!(
            !window.crosses_self_naming_threshold(),
            "one individual's many associations must not satisfy \
             \"independently learned by multiple individuals\""
        );
    }

    // --- Name derivation: deterministic, mechanical, frequency-driven ---

    #[test]
    fn derive_self_chosen_name_is_deterministic_for_the_same_facts() {
        let build = || {
            let mut window = SelfNamingWindow::with_default_capacity();
            window.record(fact(individual(1), 3));
            window.record(fact(individual(2), 3));
            window.record(fact(individual(3), 7));
            window.record(fact(individual(4), 1));
            window
        };
        assert_eq!(
            build().derive_self_chosen_name(),
            build().derive_self_chosen_name()
        );
    }

    #[test]
    fn derive_self_chosen_name_ranks_by_frequency_most_used_first() {
        let mut window = SelfNamingWindow::with_default_capacity();
        // Signal 3 used three times, signal 7 twice, signal 1 once.
        window.record(fact(individual(1), 3));
        window.record(fact(individual(2), 3));
        window.record(fact(individual(3), 3));
        window.record(fact(individual(4), 7));
        window.record(fact(individual(5), 7));
        window.record(fact(individual(6), 1));
        assert_eq!(window.derive_self_chosen_name(), "S3-S7-S1");
    }

    #[test]
    fn derive_self_chosen_name_breaks_frequency_ties_by_ascending_signal_id() {
        let mut window = SelfNamingWindow::with_default_capacity();
        // Signals 5 and 2 tied at one use each; 2 must sort first.
        window.record(fact(individual(1), 5));
        window.record(fact(individual(2), 2));
        assert_eq!(window.derive_self_chosen_name(), "S2-S5");
    }

    #[test]
    fn derive_self_chosen_name_takes_only_the_configured_top_n_signals() {
        let mut window = SelfNamingWindow::with_default_capacity();
        for signal_id in 0..8u8 {
            window.record(fact(individual(signal_id as u64), signal_id));
        }
        let name = window.derive_self_chosen_name();
        assert_eq!(name.split('-').count(), SELF_CHOSEN_NAME_SIGNAL_COUNT);
    }

    // --- Acceptance criterion: cross-region distinctness ---

    #[test]
    fn two_populations_with_different_signal_usage_patterns_produce_distinguishable_names() {
        // Simulates two different world seeds producing two
        // differently-skewed `SignalRepertoire` usage patterns: region
        // A's population mostly uses signals 0/1/2; region B's mostly
        // uses signals 5/6/7. Facts are hand-built to represent "what a
        // caller already observed," not a fabricated shortcut.
        let mut region_a = SelfNamingWindow::with_default_capacity();
        for i in 0..6u64 {
            region_a.record(fact(individual(i), (i % 3) as u8));
        }
        let mut region_b = SelfNamingWindow::with_default_capacity();
        for i in 0..6u64 {
            region_b.record(fact(individual(100 + i), 5 + (i % 3) as u8));
        }

        let name_a = region_a.derive_self_chosen_name();
        let name_b = region_b.derive_self_chosen_name();
        assert_ne!(
            name_a, name_b,
            "two populations with different SignalId usage distributions must not \
             derive the same name"
        );
    }

    #[test]
    fn identical_signal_usage_patterns_produce_the_same_name_regardless_of_which_individuals() {
        // The name is derived purely from signal-index frequency, never
        // from which `IndividualId`s happened to be involved — so two
        // populations with the *same* frequency distribution over
        // *different* individuals must still name identically. This is
        // the contrapositive check alongside the distinctness test
        // above: distinctness must come from the signal distribution
        // actually differing, not from an accidental dependency on
        // individual identity.
        let mut region_a = SelfNamingWindow::with_default_capacity();
        for i in 0..6u64 {
            region_a.record(fact(individual(i), (i % 3) as u8));
        }
        let mut region_c = SelfNamingWindow::with_default_capacity();
        for i in 0..6u64 {
            region_c.record(fact(individual(900 + i), (i % 3) as u8));
        }
        assert_eq!(
            region_a.derive_self_chosen_name(),
            region_c.derive_self_chosen_name()
        );
    }

    // --- Acceptance criterion: no English word list anywhere in the naming path ---

    /// Extracts the exact source text of one function in this file,
    /// identified by the literal text of its signature line, up to the
    /// line consisting of exactly its closing brace at the same (4-space)
    /// indentation. Shared by the two tests below so both scan the
    /// *actual* name-construction code, not a hand-copied approximation
    /// of it that could silently drift out of sync.
    fn extract_function_body(source: &str, signature_line: &str) -> String {
        let after_signature = source
            .split(signature_line)
            .nth(1)
            .unwrap_or_else(|| panic!("expected to find the exact signature line {signature_line:?}"));
        after_signature
            .split("\n    }\n")
            .next()
            .expect("function body must end with a line consisting of exactly `    }`")
            .to_string()
    }

    /// Every string literal appearing textually within `code`.
    fn string_literals(code: &str) -> Vec<String> {
        let mut literals = Vec::new();
        let mut chars = code.chars();
        while let Some(c) = chars.next() {
            if c == '"' {
                let mut literal = String::new();
                for next in chars.by_ref() {
                    if next == '"' {
                        break;
                    }
                    literal.push(next);
                }
                literals.push(literal);
            }
        }
        literals
    }

    #[test]
    fn the_name_derivation_path_contains_no_english_word_list_or_hardcoded_name() {
        // Self-inspection of this file's own source — the same idiom
        // `character.rs`'s
        // `no_forbidden_political_institution_label_appears_in_this_modules_code`
        // and `narrator.rs`'s equivalent test already use, but scoped
        // specifically to the two functions that actually *construct*
        // a self-chosen name (`signal_frequencies`, the frequency
        // reduction, and `derive_self_chosen_name`, the string-building
        // step) rather than the whole file — the whole file also
        // contains ordinary assert/doc prose (error messages, this very
        // module doc) that legitimately uses English words without
        // being part of "the naming path" the acceptance criterion
        // means. Confirms every string literal in either function's
        // body has no alphabetic run longer than a single character —
        // i.e. the only letter either function's output can ever
        // contain is the `"S"` signal-code prefix, never a word or a
        // list of words.
        let source = include_str!("naming.rs");
        let frequencies_body = extract_function_body(
            source,
            "fn signal_frequencies(&self) -> Vec<(u8, usize)> {",
        );
        let derive_name_body = extract_function_body(
            source,
            "pub fn derive_self_chosen_name(&self) -> String {",
        );

        let literals: Vec<String> = string_literals(&frequencies_body)
            .into_iter()
            .chain(string_literals(&derive_name_body))
            .collect();
        assert!(
            !literals.is_empty(),
            "expected at least the \"S{{}}\" format literal to exist"
        );
        for literal in &literals {
            let longest_alpha_run = literal
                .split(|c: char| !c.is_ascii_alphabetic())
                .map(str::len)
                .max()
                .unwrap_or(0);
            assert!(
                longest_alpha_run <= 1,
                "the name-derivation path contains a string literal (\"{literal}\") with an \
                 alphabetic run longer than a single character — its only inputs must be \
                 numeric SignalId values/frequency counts and its only output construction \
                 must be format!/numeric-to-string conversion, never an English word or a \
                 word list"
            );
        }
    }

    #[test]
    fn derive_self_chosen_name_function_body_contains_no_alphabetic_literal_longer_than_one_character(
    ) {
        // The narrowest, most local version of the same proof: just
        // `derive_self_chosen_name` itself (the function that actually
        // produces the final `String`), restated as its own standalone
        // test per the task's own suggested simplest-proof framing.
        let source = include_str!("naming.rs");
        let body = extract_function_body(
            source,
            "pub fn derive_self_chosen_name(&self) -> String {",
        );
        let literals = string_literals(&body);
        assert!(
            !literals.is_empty(),
            "expected at least the \"S{{}}\" format literal to exist"
        );
        for literal in &literals {
            let longest_alpha_run = literal
                .split(|c: char| !c.is_ascii_alphabetic())
                .map(str::len)
                .max()
                .unwrap_or(0);
            assert!(
                longest_alpha_run <= 1,
                "derive_self_chosen_name's body contains a string literal (\"{literal}\") \
                 with an alphabetic run longer than a single character — its only inputs \
                 must be numeric SignalId values and its only output construction must be \
                 format!/numeric-to-string conversion, never a word"
            );
        }
    }
}
