//! The Observer (Task D4.3) — `SPEC-discovery-and-chronicle.md` Success
//! Criterion 6, "Observer: narrator, not classifier." This module is the
//! only place in `crates/chronicle` that produces user-facing English.
//! Everything it reads is an already-computed structured fact: an
//! [`Era`] (from `era.rs`), a [`SocialDynamics`] snapshot (from
//! `character.rs`), and a slice of recent [`Event`]s (from `events.rs`).
//! It never re-derives, re-classifies, or second-guesses those facts —
//! it only turns them into sentences, via plain `match`/threshold
//! templating, no LLM (see the spec's deferred Open Question "LLM-backed
//! Observer enrichment").
//!
//! ## Why this module must never import `crates/consensus` or name
//! `NodeId`/`GatewayCapabilities` — tied to the spec's Boundary
//!
//! `SPEC-discovery-and-chronicle.md`'s Boundaries are explicit: never
//! "let `crates/consensus`'s Raft leader or `GatewayCapabilities`-
//! selected gateway node influence, or be influenced by, any simulated
//! individual's traits, behavior, or informal-influence tally...no
//! shared ID space, no function taking both a `NodeId` and an
//! `IndividualId`'s influence score." This module is where that
//! temptation would actually show up in code, not in the abstract: the
//! Observer's whole job is describing "who's informally influential" /
//! "what's the population's character," and `crates/consensus` already
//! has a real, tested, *something*-elects-*something* mechanism sitting
//! right there in the same workspace. Reaching for it here — e.g.
//! "narrate the Raft leader as the population's leader" — would be
//! exactly the god's-eye shortcut this project's Boundaries forbid,
//! because a Raft term/leader reflects **node health and election
//! timing**, not any simulated individual's behavior. `crates/consensus`
//! elects which *node* coordinates consensus/connectivity;
//! `GatewayCapabilities` selects which *node* fronts a region's traffic.
//! Neither has anything to do with which simulated individual a
//! population's narration should describe as influential — that concept
//! (see `SPEC-discovery-and-chronicle.md`'s Open Questions, "Simulated
//! population leadership") is a *separate*, not-yet-built, legitimately
//! population-behavior-derived future slice, and until it exists this
//! module has no leadership concept to narrate at all — not a
//! `Leader`/`Democracy`/`Dictatorship` stand-in borrowed from
//! infrastructure.
//!
//! Concretely, this is enforced two ways:
//! - `crates/chronicle/Cargo.toml` does not, and must not, depend on
//!   `consensus` or `openraft` — `lib.rs`'s
//!   `chronicle_cargo_toml_does_not_depend_on_any_simulation_owning_crate`
//!   test already asserted `consensus` was forbidden (from Task D2.1
//!   onward) and has been extended by this task to also forbid
//!   `openraft` by name, so even a hypothetical future dependency on the
//!   underlying Raft library directly (bypassing `crates/consensus`
//!   itself) would fail the same mechanical check.
//! - This file's own
//!   [`tests::no_function_in_this_module_references_node_id_or_consensus_infrastructure`]
//!   test inspects this file's own source text (the same self-inspection
//!   idiom `character.rs`'s `no_forbidden_political_institution_label_appears_in_this_modules_code`
//!   already uses) and fails if `NodeId`, `consensus`, or
//!   `GatewayCapabilities` ever appear in this module's real code — an
//!   import-level check, not merely a behavioral one, since nothing
//!   observable would even look wrong if this module silently started
//!   taking a `NodeId` parameter it never called (the harm is in the
//!   coupling existing at all, not in any particular runtime value it
//!   produces).
//!
//! ## Return shape: a struct of sentences, not one blob
//!
//! [`narrate`] returns [`Narration`], a small struct of independently
//! meaningful `String` fields (`era_sentence`, `dynamics_sentence`,
//! `events_sentence`), rather than one pre-joined `String`. This is
//! chosen deliberately for Task D6.1 (`digest.rs`), which the task's own
//! design guidance names as the thing this module's shape needs to
//! compose with: a digest aggregating narration *across* a time period
//! (daily/weekly/monthly/yearly) needs to compare/select individual
//! sentence categories independently — e.g. show how the era sentence
//! changed between two periods, or concatenate only the events sentences
//! across many digests while keeping one era sentence for the whole
//! period — which a single already-joined blob would force the digest
//! to re-parse back apart. [`Narration::full_report`] (an inherent
//! method, deliberately not named `to_string`/`Display` — `clippy::
//! inherent_to_string` forbids an inherent `to_string`, and this keeps
//! call sites explicit about which shape they're asking for anyway) is
//! provided for the common case of "just show me the whole report,"
//! joining the three sentences with single spaces.
//!
//! [`narrate_era`], [`narrate_dynamics`], and [`narrate_events`] are also
//! `pub` individually (not just reachable through [`narrate`]), since a
//! future caller (again, plausibly `digest.rs`) may reasonably want only
//! one category without constructing a full [`Narration`].
//!
//! ## Same facts in, same sentence out
//!
//! Every function in this file is a pure, deterministic `match`/
//! threshold template over its structured-fact input — no randomness, no
//! hidden state, no clock. The exact-string tests in this file's own
//! test module are what the acceptance criterion ("same structured facts
//! in -> same English sentence out, exact-string testable") rests on.
//!
//! ## Thresholds are placeholders, like every other threshold in this
//! crate
//!
//! [`COOPERATION_COMMON_THRESHOLD`], [`AGGRESSION_COMMON_THRESHOLD`], and
//! [`STRATIFIED_INEQUALITY_THRESHOLD`] are **placeholders, not
//! calibrated** against real measured distributions — the same
//! documented status as `era.rs`'s `REGULAR_TOOL_USE_FRACTION_THRESHOLD`
//! and `events.rs`'s `SIGNAL_OUTCOME_CONFIDENCE_THRESHOLD`/
//! `SUSTAINABLE_HARVEST_VISIT_THRESHOLD`, and the same status
//! `SPEC-discovery-and-chronicle.md`'s Open Questions section explicitly
//! flags for this exact kind of value. Each is chosen only for its
//! shape — a plain 50% majority reading of "common"/"stratified" — not
//! because it was validated against a real run.
//!
//! ## Never claims an institution this simulation doesn't earn
//!
//! No sentence produced anywhere in this file names `Democracy`/
//! `Dictatorship`/`Oligarchy` — the same real constraint `character.
//! rs`'s own `no_forbidden_political_institution_label_appears_in_this_
//! modules_code` test enforces on its *input* measurements; this file
//! enforces the identical constraint on the *narration* itself.
//!
//! `Leader`/election/rebellion language is a deliberate exception, not
//! an erosion of this rule: `social::election::ElectionState` gave the
//! population a real, mechanically-effectful leadership role (not
//! merely `chronicle::LeadershipWindow`'s earlier informal tally), so
//! naming it plainly is now reporting an earned fact rather than
//! inventing an unearned one — see `Event::LeadershipChanged`'s doc
//! comment and this file's own `no_forbidden_political_institution_
//! label_appears_in_any_narrated_sentence` test, which documents
//! exactly this history.

use crate::character::SocialDynamics;
use crate::era::Era;
use crate::events::{DeathCause, Event, LeadershipChangeReason};

/// Cooperation-rate fraction at or above which [`narrate_dynamics`]
/// describes resource sharing as "common" rather than "rare". See this
/// file's module doc, "Thresholds are placeholders."
pub const COOPERATION_COMMON_THRESHOLD: f32 = 0.5;

/// Aggression-rate fraction at or above which [`narrate_dynamics`]
/// describes aggression as "common" rather than "rare". See this file's
/// module doc, "Thresholds are placeholders."
pub const AGGRESSION_COMMON_THRESHOLD: f32 = 0.5;

/// `resource_inequality` (Gini coefficient) at or above which
/// [`narrate_dynamics`] describes the population's resource holding as
/// "stratified" rather than "egalitarian" — the same 2-axis
/// `Egalitarian`/`Stratified` reading `SPEC-discovery-and-chronicle.md`
/// Success Criterion 6 names. See this file's module doc, "Thresholds
/// are placeholders."
pub const STRATIFIED_INEQUALITY_THRESHOLD: f32 = 0.5;

/// Sentence used when [`narrate_events`] is given an empty slice —
/// pulled out as a constant so the exact-string tests and production
/// code can never drift apart.
pub const NO_NOTABLE_EVENTS_SENTENCE: &str = "No notable events have been recorded recently.";

/// The Observer's output: independently meaningful sentences, not one
/// pre-joined blob — see this file's module doc, "Return shape," for why.
/// Derives `serde::Serialize`/`Deserialize` (added by Task D6.1) so a
/// [`crate::digest::Digest`] that bundles this struct can be serialized
/// wholesale to JSON for a later API consumer — the same reason
/// `Event`/`Era`/`SocialDynamics`/`PopulationLabel` already derive it;
/// this was the one upstream type Task D6.1 found that didn't yet.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Narration {
    /// [`narrate_era`]'s output for the era this narration describes.
    pub era_sentence: String,
    /// [`narrate_dynamics`]'s output for the social-dynamics snapshot
    /// this narration describes.
    pub dynamics_sentence: String,
    /// [`narrate_events`]'s output for the recent events this narration
    /// describes.
    pub events_sentence: String,
}

impl Narration {
    /// Joins all three sentences with single spaces into one
    /// human-readable report — the common case for a caller that just
    /// wants the whole thing. Deliberately not named `to_string`
    /// (`clippy::inherent_to_string` forbids an inherent method of that
    /// name) and deliberately not `Display`, so call sites stay explicit
    /// about asking for the joined form rather than the structured one
    /// (see module doc).
    pub fn full_report(&self) -> String {
        format!(
            "{} {} {}",
            self.era_sentence, self.dynamics_sentence, self.events_sentence
        )
    }
}

/// Templates an [`Era`] into one plain, factual English sentence. See
/// `era.rs`'s own doc comments for exactly what each variant means;
/// this function adds no new judgment, it only phrases the existing
/// classification.
pub fn narrate_era(era: Era) -> String {
    match era {
        Era::NoToolUse => "No tool use has been observed.".to_string(),
        Era::OpportunisticToolUse => "Tool use is occurring opportunistically.".to_string(),
        Era::RegularToolUse => {
            "Tool use has become a regular part of daily life.".to_string()
        }
    }
}

/// Templates a [`SocialDynamics`] snapshot into one plain English
/// sentence describing cooperation, aggression, and resource inequality
/// via the simple thresholds declared above. Never names a government/
/// election/leadership concept — see this file's module doc, "Never
/// claims an institution this simulation doesn't have."
pub fn narrate_dynamics(dynamics: SocialDynamics) -> String {
    // `total_interactions == 0` is a categorically different claim
    // from "measured and below the common/rare threshold" — both cases
    // produce `cooperation_rate`/`aggression_rate` of `0.0` by
    // `character.rs`'s own documented convention, so checking the rate
    // alone cannot tell "never recorded" apart from "genuinely rare."
    // Saying "rare" when the true state is "not yet possible to
    // observe at all" is a real misnomer, caught by inspecting actual
    // live-cluster output, not a hypothetical — see `SocialDynamics::
    // total_interactions`'s doc comment.
    let (cooperation, aggression) = if dynamics.total_interactions == 0 {
        (
            "No resource-sharing interactions have been recorded yet.",
            "No incidents of aggression have been recorded yet.",
        )
    } else {
        (
            if dynamics.cooperation_rate >= COOPERATION_COMMON_THRESHOLD {
                "Resource sharing among individuals is common."
            } else {
                "Resource sharing among individuals is rare."
            },
            if dynamics.aggression_rate >= AGGRESSION_COMMON_THRESHOLD {
                "Reports of aggression are common."
            } else {
                "Reports of aggression are rare."
            },
        )
    };
    let inequality = if dynamics.resource_inequality >= STRATIFIED_INEQUALITY_THRESHOLD {
        "Resources are held unevenly across the population."
    } else {
        "Resources are held fairly evenly across the population."
    };
    format!("{cooperation} {aggression} {inequality}")
}

/// Templates one [`Event`] into a short lowercase clause, with no
/// leading capital and no trailing punctuation, suitable for joining
/// with other clauses by [`narrate_events`]. Deliberately does not name
/// the specific `IndividualId` involved — the task's own example
/// phrasing ("a tool-assisted hunt succeeded; an individual died of
/// starvation") stays at the level of "what kind of notable thing
/// happened," not "which individual," which is also the level every
/// other sentence in this file operates at.
fn narrate_event_clause(event: &Event) -> String {
    match event {
        Event::ToolAssistedHuntSucceeded { .. } => "a tool-assisted hunt succeeded".to_string(),
        Event::ScavengedCarrion { .. } => "an individual scavenged carrion".to_string(),
        Event::CraftedObject { .. } => "an individual crafted a tool".to_string(),
        Event::SignalOutcomeAssociationLearned { .. } => {
            "an individual learned a new signal association".to_string()
        }
        Event::SustainableHarvestObserved { .. } => {
            "sustainable harvesting was observed".to_string()
        }
        Event::IndividualDied { cause, .. } => match cause {
            DeathCause::Starvation => "an individual died of starvation".to_string(),
            DeathCause::Exhaustion => "an individual died of exhaustion".to_string(),
            DeathCause::Injury => "an individual died from an injury".to_string(),
            DeathCause::Predation => "an individual was killed by a predator".to_string(),
            DeathCause::Dehydration => "an individual died of dehydration".to_string(),
            DeathCause::OldAge => "an individual died of old age".to_string(),
            DeathCause::Unknown => "an individual died of an undetermined cause".to_string(),
        },
        Event::EraTransitioned { .. } => "the population's era classification changed".to_string(),
        Event::PopulationNamed { .. } => "the population chose a name".to_string(),
        Event::LeadershipChanged { reason, .. } => match reason {
            LeadershipChangeReason::FirstElection => {
                "the population elected its first leader".to_string()
            }
            LeadershipChangeReason::Rebellion => {
                "a rebellion deposed the sitting leader".to_string()
            }
            LeadershipChangeReason::Succession => {
                "the leader died and a successor took power".to_string()
            }
            LeadershipChangeReason::TermCompleted => {
                "the leader's term ended and a new election was held".to_string()
            }
        },
        Event::IndividualMigrated { .. } => {
            "an individual migrated into the region from a neighbour".to_string()
        }
        Event::ContactResolved { friendly, .. } => if *friendly {
            "a border meeting resolved peacefully and resources were traded".to_string()
        } else {
            "a border meeting turned into a skirmish".to_string()
        },
        // Deliberately modest wording, not "an individual evolved" or
        // similar — see Event::BrainConverted's own doc comment for
        // why this is honestly a narrow fact in today's Tabular-only
        // population, not a narrative architecture change.
        Event::BrainConverted { .. } => {
            "an individual's experience was reorganized at a real life milestone".to_string()
        }
        Event::MigrationEventTriggered { count, .. } => {
            format!("a migration event sent {count} individuals to found a new settlement elsewhere")
        }
    }
}

/// Templates a slice of recent [`Event`]s into one sentence surfacing
/// each as a semicolon-joined clause, e.g. "Notable recent events: a
/// tool-assisted hunt succeeded; an individual died of starvation." An
/// empty slice produces [`NO_NOTABLE_EVENTS_SENTENCE`] rather than an
/// empty or malformed sentence. Events are rendered in the order given
/// — this function has no opinion on ordering/selection policy (e.g.
/// "most recent N," "one per kind"); that is a caller's (eventually
/// `digest.rs`'s) decision about what counts as "recent."
pub fn narrate_events(recent_events: &[Event]) -> String {
    if recent_events.is_empty() {
        return NO_NOTABLE_EVENTS_SENTENCE.to_string();
    }
    let clauses: Vec<String> = recent_events.iter().map(narrate_event_clause).collect();
    format!("Notable recent events: {}.", clauses.join("; "))
}

/// The Observer's single entry point: templates an [`Era`], a
/// [`SocialDynamics`] snapshot, and a slice of recent [`Event`]s into a
/// [`Narration`]. See this file's module doc for the exact signature
/// rationale and the "same facts in, same sentence out" guarantee.
pub fn narrate(era: Era, dynamics: SocialDynamics, recent_events: &[Event]) -> Narration {
    Narration {
        era_sentence: narrate_era(era),
        dynamics_sentence: narrate_dynamics(dynamics),
        events_sentence: narrate_events(recent_events),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use identifiers::IndividualId;

    fn individual(n: u64) -> IndividualId {
        IndividualId::new(n)
    }

    fn dynamics(cooperation_rate: f32, aggression_rate: f32, resource_inequality: f32) -> SocialDynamics {
        SocialDynamics {
            cooperation_rate,
            aggression_rate,
            resource_inequality,
            // Nonzero so existing rate-threshold tests exercise the
            // branches they were written for, not the newer
            // zero-interactions "never recorded" branch.
            total_interactions: 1,
        }
    }

    // --- Import-level dependency-restraint check (acceptance criterion 2) ---

    #[test]
    fn no_function_in_this_module_references_node_id_or_consensus_infrastructure() {
        // Self-inspection of this file's own source, the same idiom
        // `character.rs`'s `no_forbidden_political_institution_label_appears_in_this_modules_code`
        // already uses. Doc-comment lines are stripped first since this
        // module's own module doc *discusses* the forbidden names (to
        // explain why they must never appear in real code below); the
        // test module itself is excluded from the haystack for the same
        // reason this needle list is real code that necessarily names
        // the forbidden words in order to check for them.
        let source = include_str!("narrator.rs");
        let production_code = source
            .split("#[cfg(test)]")
            .next()
            .expect("module must have a production-code section before any #[cfg(test)]");
        let code_only: String = production_code
            .lines()
            .filter(|line| {
                let trimmed = line.trim_start();
                !(trimmed.starts_with("//!")
                    || trimmed.starts_with("///")
                    || trimmed.starts_with("//"))
            })
            .collect::<Vec<_>>()
            .join("\n");
        for forbidden in ["NodeId", "consensus", "GatewayCapabilities", "openraft"] {
            assert!(
                !code_only.contains(forbidden),
                "crates/chronicle/src/narrator.rs's real code must never reference \
                 `{forbidden}` — the Observer must never borrow infrastructure-level \
                 node/consensus/gateway election as a stand-in for population \
                 leadership (see module doc and SPEC-discovery-and-chronicle.md's \
                 Boundaries)"
            );
        }
    }

    // --- Era sentences, exact-string (acceptance criterion 1) ---

    #[test]
    fn narrate_era_no_tool_use() {
        assert_eq!(narrate_era(Era::NoToolUse), "No tool use has been observed.");
    }

    #[test]
    fn narrate_era_opportunistic_tool_use() {
        assert_eq!(
            narrate_era(Era::OpportunisticToolUse),
            "Tool use is occurring opportunistically."
        );
    }

    #[test]
    fn narrate_era_regular_tool_use() {
        assert_eq!(
            narrate_era(Era::RegularToolUse),
            "Tool use has become a regular part of daily life."
        );
    }

    #[test]
    fn narrate_era_is_deterministic_same_input_same_output() {
        assert_eq!(narrate_era(Era::NoToolUse), narrate_era(Era::NoToolUse));
    }

    // --- Social dynamics sentences, exact-string, all four threshold
    // combinations (acceptance criterion 1) ---

    #[test]
    fn dynamics_both_common_and_stratified() {
        let d = dynamics(0.9, 0.9, 0.9);
        assert_eq!(
            narrate_dynamics(d),
            "Resource sharing among individuals is common. Reports of aggression are common. \
             Resources are held unevenly across the population."
        );
    }

    #[test]
    fn zero_recorded_interactions_says_never_recorded_not_rare() {
        // The actual misnomer this project's live cluster surfaced:
        // a population with total_interactions == 0 must never be
        // narrated as "rare" (which implies it happens, just
        // infrequently) — it must say interactions have never been
        // recorded at all. cooperation_rate/aggression_rate are both
        // 0.0 here (character.rs's documented zero-total convention),
        // same raw numbers `dynamics_both_rare_and_egalitarian` uses,
        // but the correct sentence differs because total_interactions
        // differs.
        let d = SocialDynamics {
            cooperation_rate: 0.0,
            aggression_rate: 0.0,
            resource_inequality: 0.1,
            total_interactions: 0,
        };
        assert_eq!(
            narrate_dynamics(d),
            "No resource-sharing interactions have been recorded yet. \
             No incidents of aggression have been recorded yet. \
             Resources are held fairly evenly across the population."
        );
    }

    #[test]
    fn dynamics_both_rare_and_egalitarian() {
        let d = dynamics(0.1, 0.1, 0.1);
        assert_eq!(
            narrate_dynamics(d),
            "Resource sharing among individuals is rare. Reports of aggression are rare. \
             Resources are held fairly evenly across the population."
        );
    }

    #[test]
    fn dynamics_cooperative_and_low_aggression_but_stratified() {
        let d = dynamics(0.9, 0.1, 0.9);
        assert_eq!(
            narrate_dynamics(d),
            "Resource sharing among individuals is common. Reports of aggression are rare. \
             Resources are held unevenly across the population."
        );
    }

    #[test]
    fn dynamics_rare_cooperation_and_high_aggression_but_egalitarian() {
        let d = dynamics(0.1, 0.9, 0.1);
        assert_eq!(
            narrate_dynamics(d),
            "Resource sharing among individuals is rare. Reports of aggression are common. \
             Resources are held fairly evenly across the population."
        );
    }

    #[test]
    fn dynamics_thresholds_are_inclusive_at_the_exact_boundary() {
        let d = dynamics(
            COOPERATION_COMMON_THRESHOLD,
            AGGRESSION_COMMON_THRESHOLD,
            STRATIFIED_INEQUALITY_THRESHOLD,
        );
        assert_eq!(
            narrate_dynamics(d),
            "Resource sharing among individuals is common. Reports of aggression are common. \
             Resources are held unevenly across the population."
        );
    }

    #[test]
    fn narrate_dynamics_is_deterministic_same_input_same_output() {
        let d = dynamics(0.42, 0.17, 0.63);
        assert_eq!(narrate_dynamics(d), narrate_dynamics(d));
    }

    // --- Events sentences, exact-string (acceptance criterion 1) ---

    #[test]
    fn narrate_events_empty_slice() {
        assert_eq!(narrate_events(&[]), NO_NOTABLE_EVENTS_SENTENCE);
    }

    #[test]
    fn narrate_events_single_event() {
        let events = [Event::ToolAssistedHuntSucceeded {
            individual: individual(1),
            tick: 10,
        }];
        assert_eq!(
            narrate_events(&events),
            "Notable recent events: a tool-assisted hunt succeeded."
        );
    }

    #[test]
    fn narrate_events_matches_the_tasks_own_example_phrasing() {
        let events = [
            Event::ToolAssistedHuntSucceeded {
                individual: individual(1),
                tick: 10,
            },
            Event::IndividualDied {
                individual: individual(2),
                cause: DeathCause::Starvation,
                tick: 11,
            },
        ];
        assert_eq!(
            narrate_events(&events),
            "Notable recent events: a tool-assisted hunt succeeded; an individual died of starvation."
        );
    }

    #[test]
    fn narrate_events_covers_every_event_variant_and_death_cause() {
        let individual_id = individual(1);
        let cases = [
            (
                Event::ToolAssistedHuntSucceeded {
                    individual: individual_id,
                    tick: 1,
                },
                "a tool-assisted hunt succeeded",
            ),
            (
                Event::ScavengedCarrion {
                    individual: individual_id,
                    tick: 1,
                },
                "an individual scavenged carrion",
            ),
            (
                Event::CraftedObject {
                    individual: individual_id,
                    tick: 1,
                },
                "an individual crafted a tool",
            ),
            (
                Event::SignalOutcomeAssociationLearned {
                    individual: individual_id,
                    tick: 1,
                },
                "an individual learned a new signal association",
            ),
            (
                Event::SustainableHarvestObserved {
                    individual: individual_id,
                    tick: 1,
                },
                "sustainable harvesting was observed",
            ),
            (
                Event::IndividualDied {
                    individual: individual_id,
                    cause: DeathCause::Starvation,
                    tick: 1,
                },
                "an individual died of starvation",
            ),
            (
                Event::IndividualDied {
                    individual: individual_id,
                    cause: DeathCause::Exhaustion,
                    tick: 1,
                },
                "an individual died of exhaustion",
            ),
            (
                Event::IndividualDied {
                    individual: individual_id,
                    cause: DeathCause::Injury,
                    tick: 1,
                },
                "an individual died from an injury",
            ),
            (
                Event::IndividualDied {
                    individual: individual_id,
                    cause: DeathCause::Predation,
                    tick: 1,
                },
                "an individual was killed by a predator",
            ),
            (
                Event::IndividualDied {
                    individual: individual_id,
                    cause: DeathCause::Dehydration,
                    tick: 1,
                },
                "an individual died of dehydration",
            ),
            (
                Event::IndividualDied {
                    individual: individual_id,
                    cause: DeathCause::OldAge,
                    tick: 1,
                },
                "an individual died of old age",
            ),
            (
                Event::IndividualDied {
                    individual: individual_id,
                    cause: DeathCause::Unknown,
                    tick: 1,
                },
                "an individual died of an undetermined cause",
            ),
            (Event::EraTransitioned { tick: 1 }, "the population's era classification changed"),
            (Event::PopulationNamed { tick: 1 }, "the population chose a name"),
            (
                Event::LeadershipChanged {
                    previous: None,
                    new: Some(individual_id),
                    reason: LeadershipChangeReason::FirstElection,
                    tick: 1,
                },
                "the population elected its first leader",
            ),
            (
                Event::LeadershipChanged {
                    previous: Some(individual(2)),
                    new: Some(individual_id),
                    reason: LeadershipChangeReason::Rebellion,
                    tick: 1,
                },
                "a rebellion deposed the sitting leader",
            ),
            (
                Event::LeadershipChanged {
                    previous: Some(individual(2)),
                    new: Some(individual_id),
                    reason: LeadershipChangeReason::Succession,
                    tick: 1,
                },
                "the leader died and a successor took power",
            ),
            (
                Event::LeadershipChanged {
                    previous: Some(individual(2)),
                    new: Some(individual_id),
                    reason: LeadershipChangeReason::TermCompleted,
                    tick: 1,
                },
                "the leader's term ended and a new election was held",
            ),
            (
                Event::IndividualMigrated {
                    individual: individual_id,
                    source_region: identifiers::RegionId::new(0),
                    tick: 1,
                },
                "an individual migrated into the region from a neighbour",
            ),
            (
                Event::ContactResolved {
                    individual: individual_id,
                    friendly: true,
                    tick: 1,
                },
                "a border meeting resolved peacefully and resources were traded",
            ),
            (
                Event::ContactResolved {
                    individual: individual_id,
                    friendly: false,
                    tick: 1,
                },
                "a border meeting turned into a skirmish",
            ),
            (
                Event::MigrationEventTriggered {
                    source_region: identifiers::RegionId::new(0),
                    destination_region: identifiers::RegionId::new(1),
                    count: 13,
                    tick: 1,
                },
                "a migration event sent 13 individuals to found a new settlement elsewhere",
            ),
        ];
        for (event, expected_clause) in cases {
            assert_eq!(
                narrate_events(&[event]),
                format!("Notable recent events: {expected_clause}."),
                "unexpected narration for {event:?}"
            );
        }
    }

    #[test]
    fn narrate_events_preserves_given_order_and_joins_with_semicolons() {
        let events = [
            Event::CraftedObject {
                individual: individual(1),
                tick: 1,
            },
            Event::ScavengedCarrion {
                individual: individual(2),
                tick: 2,
            },
            Event::SustainableHarvestObserved {
                individual: individual(3),
                tick: 3,
            },
        ];
        assert_eq!(
            narrate_events(&events),
            "Notable recent events: an individual crafted a tool; an individual scavenged carrion; \
             sustainable harvesting was observed."
        );
    }

    #[test]
    fn narrate_events_is_deterministic_same_input_same_output() {
        let events = [Event::ScavengedCarrion {
            individual: individual(1),
            tick: 1,
        }];
        assert_eq!(narrate_events(&events), narrate_events(&events));
    }

    // --- Full narrate()/Narration composition ---

    #[test]
    fn narrate_composes_all_three_sentences_independently() {
        let era = Era::RegularToolUse;
        let dyn_facts = dynamics(0.9, 0.1, 0.2);
        let events = [Event::CraftedObject {
            individual: individual(1),
            tick: 5,
        }];

        let narration = narrate(era, dyn_facts, &events);

        assert_eq!(narration.era_sentence, narrate_era(era));
        assert_eq!(narration.dynamics_sentence, narrate_dynamics(dyn_facts));
        assert_eq!(narration.events_sentence, narrate_events(&events));
    }

    #[test]
    fn narration_full_report_joins_all_three_sentences_with_spaces() {
        let era = Era::NoToolUse;
        let dyn_facts = dynamics(0.1, 0.1, 0.1);
        let events: [Event; 0] = [];

        let narration = narrate(era, dyn_facts, &events);
        assert_eq!(
            narration.full_report(),
            format!(
                "{} {} {}",
                narrate_era(era),
                narrate_dynamics(dyn_facts),
                narrate_events(&events)
            )
        );
    }

    #[test]
    fn narrate_is_deterministic_same_structured_facts_in_same_sentences_out() {
        let era = Era::OpportunisticToolUse;
        let dyn_facts = dynamics(0.3, 0.6, 0.4);
        let events = [Event::ToolAssistedHuntSucceeded {
            individual: individual(7),
            tick: 20,
        }];

        let first = narrate(era, dyn_facts, &events);
        let second = narrate(era, dyn_facts, &events);
        assert_eq!(first, second);
    }

    // --- Never claims an institution this simulation doesn't have ---
    //
    // `"Leader"`/`"leader"` were originally on this forbidden list too,
    // back when SPEC-discovery-and-chronicle.md's Success Criterion 6
    // first wrote this rule — informal influence had no mechanical
    // reality then, so naming it "leader" would have been exactly the
    // kind of unearned institution label this test exists to catch.
    // A later, explicit product decision (not an oversight) gave the
    // population a real, mechanically-effectful elected leader
    // (`social::election::ElectionState`) and asked the newspaper to
    // say so plainly — see `Event::LeadershipChanged`'s doc comment and
    // `narrate_event_clause`'s `LeadershipChangeReason` arm. `Democracy`/
    // `Dictatorship`/`Oligarchy` remain forbidden: nothing in this
    // project models a *system* of government, only a single earned
    // leadership role, so those three institution labels are still
    // unearned.

    #[test]
    fn no_forbidden_political_institution_label_appears_in_any_narrated_sentence() {
        let era_sentences = [Era::NoToolUse, Era::OpportunisticToolUse, Era::RegularToolUse]
            .into_iter()
            .map(narrate_era);
        let dynamics_sentences = [
            dynamics(0.0, 0.0, 0.0),
            dynamics(1.0, 1.0, 1.0),
            dynamics(0.5, 0.5, 0.5),
        ]
        .into_iter()
        .map(narrate_dynamics);
        let all_sentences: Vec<String> = era_sentences.chain(dynamics_sentences).collect();

        for forbidden in ["Democracy", "Dictatorship", "Oligarchy"] {
            for sentence in &all_sentences {
                assert!(
                    !sentence.contains(forbidden),
                    "narrated sentence `{sentence}` must never contain the forbidden \
                     institution label `{forbidden}`"
                );
            }
        }
    }
}
