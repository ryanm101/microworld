//! Reliable messaging and fault-injection built on top of `platform-api`'s
//! `Transport` trait. Real network implementations (UDP, ESP-NOW) live in
//! `platforms/*`; this crate holds platform-independent transport logic.

mod fragment;
mod reliable;
mod simulated;

pub use fragment::{fragment_message, FragmentReassembler};
pub use reliable::{DeliveredMessage, ReliableChannel, ReliableChannelConfig};
pub use simulated::{SimulatedNetwork, SimulatedNetworkConfig, SimulatedTransport};
