//! Social mechanics (SPEC-communication-social.md §27-28). This first
//! slice covers individual recognition only — imitation, resource
//! transfer, cooperation, and aggression/injury are follow-up work
//! (see `tasks/todo-communication-social.md`).

mod recognition;

pub use recognition::{RecognitionConfig, RecognitionMemory};
