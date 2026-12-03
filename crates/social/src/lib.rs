//! Social mechanics (SPEC-communication-social.md §27-28). This first
//! slice covers individual recognition only — imitation, resource
//! transfer, cooperation, and aggression/injury are follow-up work
//! (see `tasks/todo-communication-social.md`).

mod contact;
mod election;
mod history;
mod imitation;
mod interaction;
mod recognition;

pub use contact::{
    resolve_contact, resolve_contact_for_destination, ContactDecision, PopulationMoodTally,
    ADVERSARIAL_THRESHOLD, AGGRESSION_WEIGHT, MOOD_TALLY_CAPACITY, MOOD_WEIGHT,
    RISK_TOLERANCE_WEIGHT,
};
pub use election::{
    ElectionOutcome, ElectionState, LEADER_IMITATION_BONUS, REBELLION_MARGIN,
    REBELLION_SUSTAIN_OBSERVATIONS, TERM_LENGTH_TICKS,
};
pub use history::{
    InteractionHistory, InteractionHistoryConfig, InteractionKind, InteractionRecord,
};
pub use imitation::{imitate, imitate_sequence};
pub use interaction::{inflict_injury, transfer_resources, InjuryError, TransferError};
pub use recognition::{RecognitionConfig, RecognitionMemory};
