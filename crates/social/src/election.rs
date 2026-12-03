//! Formal leadership elections — a gameplay-affecting evolution of the
//! purely-observational `chronicle::LeadershipWindow` tally
//! (SPEC-discovery-and-chronicle.md's "simulated informal leadership"
//! Open Question). That window is, by explicit design
//! (`chronicle::leadership`'s own module doc, "Read-only,
//! measurement-only"), never allowed to feed back into any simulation
//! mechanic. This module is the deliberate, separate place a *real*
//! mechanical leader status lives instead — it shares the same
//! underlying event stream (`simulation_core::apply_tick_imitation`'s
//! real, per-tick `Vec<IndividualId>` of who got imitated) but keeps
//! its own independent tally, so chronicle's invariant stays intact
//! while gameplay gets a real elected leader.
//!
//! ## Term length
//!
//! [`TERM_LENGTH_TICKS`] is a literal UK-style 4-year term, using this
//! project's established `144` ticks/day convention
//! (`chronicle::digest::DAILY_TICKS`). Most observed live runs so far
//! span only a few thousand ticks before population pressure or
//! mortality dominates, so a full term rarely completes in practice —
//! [`ElectionState::advance`]'s rebellion path (see below) is expected
//! to be the common real trigger, with term completion the rare,
//! honest-to-the-analogy case when a population survives that long.
//!
//! ## Rebellion: sustained, not momentary
//!
//! A single tick where a challenger's tally edges ahead of the sitting
//! leader is noise, not a rebellion — the same "recency window, not a
//! single sample" discipline `chronicle::era`/`chronicle::naming`
//! already apply to their own classifications. A challenger must lead
//! the sitting leader by at least [`REBELLION_MARGIN`] real imitation
//! events, and sustain that lead across [`REBELLION_SUSTAIN_
//! OBSERVATIONS`] consecutive `advance` calls, before being deposed.
//!
//! ## Known limitation: live-memory only, not persisted
//!
//! Same documented status as `chronicle::LeadershipWindow`'s own
//! gap: this state lives only in `region-node`'s live process memory,
//! not in any checkpoint. A region-node restart loses the sitting
//! leader and the tally, and a new leader must be (re-)elected from
//! scratch. Acceptable for this first pass since nothing yet depends
//! on leadership surviving a restart; revisit if that changes.

use std::collections::VecDeque;

use identifiers::IndividualId;

/// 4 UK-style years at this project's `144`-ticks-per-day convention —
/// see this file's module doc ("Term length").
pub const TERM_LENGTH_TICKS: u64 = 4 * 365 * 144;

/// Multiplier applied to a sitting leader's reward when nearby
/// individuals evaluate imitation salience (see
/// `simulation_core::apply_tick_imitation`'s caller-supplied leader
/// bonus) — the leader's real, demonstrated actions propagate through
/// the population faster than an ordinary individual's. Placeholder,
/// not yet calibrated against a real measurement.
pub const LEADER_IMITATION_BONUS: f32 = 1.5;

/// How many more real imitation-events, within the tally's window, a
/// challenger must hold over the sitting leader before being
/// considered to be overtaking them at all — see this file's module
/// doc ("Rebellion: sustained, not momentary"). Placeholder.
pub const REBELLION_MARGIN: usize = 5;

/// How many consecutive `ElectionState::advance` calls a challenger
/// must sustain at least `REBELLION_MARGIN` before the lead counts as
/// a real rebellion. Placeholder.
pub const REBELLION_SUSTAIN_OBSERVATIONS: u32 = 3;

/// Capacity of the gameplay-owned imitation tally this module keeps —
/// deliberately the same shape as `chronicle::LeadershipWindow`'s ring
/// buffer, but a wholly separate instance (see this file's module doc
/// for why the two must never share state).
pub const ELECTION_TALLY_CAPACITY: usize = 50;

/// What happened as a result of one [`ElectionState::advance`] call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElectionOutcome {
    /// No transition this call — the sitting leader (if any) holds.
    NoChange,
    /// No leader existed yet, and a real tally finally produced one.
    FirstElection(IndividualId),
    /// The sitting leader died; `incoming` is the best-ranked living
    /// alternative, if the tally has one yet.
    Succession {
        deceased: IndividualId,
        incoming: Option<IndividualId>,
    },
    /// A challenger sustained a real lead over the sitting leader long
    /// enough to count as a rebellion.
    Rebellion {
        deposed: IndividualId,
        incoming: IndividualId,
    },
    /// The sitting leader's term reached [`TERM_LENGTH_TICKS`] and a
    /// fresh election was held from the current tally.
    TermCompleted {
        outgoing: IndividualId,
        incoming: IndividualId,
    },
}

/// Gameplay-owned election state for one region — see this file's
/// module doc for why this must never be confused with, or share
/// storage with, `chronicle::LeadershipWindow`.
#[derive(Debug, Clone)]
pub struct ElectionState {
    tally: VecDeque<IndividualId>,
    leader: Option<IndividualId>,
    term_start_tick: u64,
    rebellion_watch: Option<(IndividualId, u32)>,
}

impl Default for ElectionState {
    fn default() -> Self {
        Self::new()
    }
}

impl ElectionState {
    pub fn new() -> Self {
        Self {
            tally: VecDeque::with_capacity(ELECTION_TALLY_CAPACITY),
            leader: None,
            term_start_tick: 0,
            rebellion_watch: None,
        }
    }

    /// The current sitting leader, if a real election has ever
    /// produced one.
    pub fn leader(&self) -> Option<IndividualId> {
        self.leader
    }

    /// Record one real imitation-observation fact — the same per-tick
    /// `simulation_core::apply_tick_imitation` output chronicle's own
    /// `LeadershipWindow::record` is fed from, kept in this module's
    /// own independent tally.
    pub fn record_imitation(&mut self, demonstrator: IndividualId) {
        if self.tally.len() >= ELECTION_TALLY_CAPACITY {
            self.tally.pop_front();
        }
        self.tally.push_back(demonstrator);
    }

    /// Ranks every demonstrator currently in the tally, most-imitated
    /// first, ties broken by ascending `IndividualId` — the same
    /// deterministic discipline `chronicle::LeadershipWindow::most_
    /// imitated` already uses.
    fn ranked(&self) -> Vec<(IndividualId, usize)> {
        let mut counts: std::collections::HashMap<IndividualId, usize> =
            std::collections::HashMap::new();
        for id in &self.tally {
            *counts.entry(*id).or_insert(0) += 1;
        }
        let mut ranked: Vec<(IndividualId, usize)> = counts.into_iter().collect();
        ranked.sort_by(|(id_a, count_a), (id_b, count_b)| count_b.cmp(count_a).then(id_a.cmp(id_b)));
        ranked
    }

    /// Advance the election state machine by one evaluation. Call once
    /// per tick (after recording this tick's real imitation events, if
    /// any) with whether the sitting leader is still alive.
    pub fn advance(&mut self, tick: u64, leader_is_alive: impl Fn(IndividualId) -> bool) -> ElectionOutcome {
        let ranked = self.ranked();

        let Some(leader_id) = self.leader else {
            return match ranked.first() {
                Some((top_id, _)) => {
                    self.leader = Some(*top_id);
                    self.term_start_tick = tick;
                    ElectionOutcome::FirstElection(*top_id)
                }
                None => ElectionOutcome::NoChange,
            };
        };

        if !leader_is_alive(leader_id) {
            let incoming = ranked.iter().find(|(id, _)| *id != leader_id).map(|(id, _)| *id);
            self.leader = incoming;
            self.term_start_tick = tick;
            self.rebellion_watch = None;
            return ElectionOutcome::Succession {
                deceased: leader_id,
                incoming,
            };
        }

        let leader_count = ranked
            .iter()
            .find(|(id, _)| *id == leader_id)
            .map(|(_, count)| *count)
            .unwrap_or(0);
        let challenger = ranked.iter().find(|(id, _)| *id != leader_id);

        if let Some((challenger_id, challenger_count)) = challenger {
            if *challenger_count >= leader_count + REBELLION_MARGIN {
                let streak = match self.rebellion_watch {
                    Some((watched, streak)) if watched == *challenger_id => streak + 1,
                    _ => 1,
                };
                if streak >= REBELLION_SUSTAIN_OBSERVATIONS {
                    let deposed = leader_id;
                    self.leader = Some(*challenger_id);
                    self.term_start_tick = tick;
                    self.rebellion_watch = None;
                    return ElectionOutcome::Rebellion {
                        deposed,
                        incoming: *challenger_id,
                    };
                }
                self.rebellion_watch = Some((*challenger_id, streak));
            } else {
                self.rebellion_watch = None;
            }
        } else {
            self.rebellion_watch = None;
        }

        if tick.saturating_sub(self.term_start_tick) >= TERM_LENGTH_TICKS {
            if let Some((top_id, _)) = ranked.first() {
                let outgoing = leader_id;
                self.leader = Some(*top_id);
                self.term_start_tick = tick;
                self.rebellion_watch = None;
                return ElectionOutcome::TermCompleted {
                    outgoing,
                    incoming: *top_id,
                };
            }
        }

        ElectionOutcome::NoChange
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u64) -> IndividualId {
        IndividualId::new(n)
    }

    fn always_alive(_: IndividualId) -> bool {
        true
    }

    #[test]
    fn a_fresh_state_has_no_leader_and_advancing_with_an_empty_tally_changes_nothing() {
        let mut state = ElectionState::new();
        assert_eq!(state.leader(), None);
        assert_eq!(state.advance(0, always_alive), ElectionOutcome::NoChange);
        assert_eq!(state.leader(), None);
    }

    #[test]
    fn the_first_real_tally_produces_a_first_election() {
        let mut state = ElectionState::new();
        state.record_imitation(id(7));
        state.record_imitation(id(7));
        state.record_imitation(id(2));
        let outcome = state.advance(10, always_alive);
        assert_eq!(outcome, ElectionOutcome::FirstElection(id(7)));
        assert_eq!(state.leader(), Some(id(7)));
    }

    #[test]
    fn a_momentary_lead_below_the_rebellion_margin_never_deposes_the_leader() {
        let mut state = ElectionState::new();
        state.record_imitation(id(1));
        state.advance(0, always_alive);
        assert_eq!(state.leader(), Some(id(1)));

        for _ in 0..(REBELLION_MARGIN - 1) {
            state.record_imitation(id(2));
        }
        for tick in 1..50 {
            let outcome = state.advance(tick, always_alive);
            assert_eq!(outcome, ElectionOutcome::NoChange);
        }
        assert_eq!(state.leader(), Some(id(1)));
    }

    #[test]
    fn a_margin_exceeding_lead_that_is_not_sustained_never_deposes_the_leader() {
        let mut state = ElectionState::new();
        state.record_imitation(id(1));
        state.advance(0, always_alive);

        for _ in 0..REBELLION_MARGIN {
            state.record_imitation(id(2));
        }
        // Only one observation at the qualifying margin, then the
        // challenger's lead evaporates before it can sustain.
        assert_eq!(state.advance(1, always_alive), ElectionOutcome::NoChange);
        for _ in 0..REBELLION_MARGIN {
            state.record_imitation(id(1));
        }
        assert_eq!(state.advance(2, always_alive), ElectionOutcome::NoChange);
        assert_eq!(state.leader(), Some(id(1)));
    }

    #[test]
    fn a_margin_exceeding_lead_sustained_long_enough_is_a_real_rebellion() {
        let mut state = ElectionState::new();
        state.record_imitation(id(1));
        state.advance(0, always_alive);
        assert_eq!(state.leader(), Some(id(1)));

        // The leader's own initial tally entry means the challenger
        // must clear `REBELLION_MARGIN` *plus* that starting count —
        // `+ 1` per round comfortably covers it and keeps clearing it
        // on every subsequent round too.
        let mut last_outcome = ElectionOutcome::NoChange;
        for tick in 1..=REBELLION_SUSTAIN_OBSERVATIONS as u64 {
            for _ in 0..(REBELLION_MARGIN + 1) {
                state.record_imitation(id(2));
            }
            last_outcome = state.advance(tick, always_alive);
        }
        assert_eq!(
            last_outcome,
            ElectionOutcome::Rebellion {
                deposed: id(1),
                incoming: id(2),
            }
        );
        assert_eq!(state.leader(), Some(id(2)));
    }

    #[test]
    fn a_dead_leader_triggers_an_immediate_succession_not_a_sustained_rebellion() {
        let mut state = ElectionState::new();
        state.record_imitation(id(1));
        state.advance(0, always_alive);
        state.record_imitation(id(2));

        let outcome = state.advance(1, |leader| leader != id(1));
        assert_eq!(
            outcome,
            ElectionOutcome::Succession {
                deceased: id(1),
                incoming: Some(id(2)),
            }
        );
        assert_eq!(state.leader(), Some(id(2)));
    }

    #[test]
    fn a_dead_leader_with_no_other_candidate_leaves_a_real_vacancy() {
        let mut state = ElectionState::new();
        state.record_imitation(id(1));
        state.advance(0, always_alive);

        let outcome = state.advance(1, |_| false);
        assert_eq!(
            outcome,
            ElectionOutcome::Succession {
                deceased: id(1),
                incoming: None,
            }
        );
        assert_eq!(state.leader(), None);
    }

    #[test]
    fn a_full_term_with_no_rebellion_completes_and_re_elects_from_the_current_tally() {
        let mut state = ElectionState::new();
        state.record_imitation(id(1));
        state.advance(0, always_alive);

        state.record_imitation(id(1));
        let outcome = state.advance(TERM_LENGTH_TICKS, always_alive);
        assert_eq!(
            outcome,
            ElectionOutcome::TermCompleted {
                outgoing: id(1),
                incoming: id(1),
            }
        );
    }

    #[test]
    fn a_rebellion_takes_priority_over_a_simultaneously_expiring_term() {
        let mut state = ElectionState::new();
        state.record_imitation(id(1));
        state.advance(0, always_alive);

        // Ticks chosen so the term's expiry and the rebellion's final
        // sustaining observation land on the exact same `advance` call
        // — only then does this test actually exercise the priority
        // rule it's named for.
        let first_tick = TERM_LENGTH_TICKS - REBELLION_SUSTAIN_OBSERVATIONS as u64 + 1;
        let mut last_outcome = ElectionOutcome::NoChange;
        for offset in 0..REBELLION_SUSTAIN_OBSERVATIONS as u64 {
            for _ in 0..(REBELLION_MARGIN + 1) {
                state.record_imitation(id(2));
            }
            last_outcome = state.advance(first_tick + offset, always_alive);
        }
        assert_eq!(
            last_outcome,
            ElectionOutcome::Rebellion {
                deposed: id(1),
                incoming: id(2),
            }
        );
    }
}
