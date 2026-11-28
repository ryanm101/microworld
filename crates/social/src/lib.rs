//! Social mechanics (SPEC-communication-social.md §27-28). This first
//! slice covers individual recognition only — imitation, resource
//! transfer, cooperation, and aggression/injury are follow-up work
//! (see `tasks/todo-communication-social.md`).

mod interaction;
mod recognition;

pub use interaction::{inflict_injury, transfer_resources, InjuryError, TransferError};
pub use recognition::{RecognitionConfig, RecognitionMemory};
