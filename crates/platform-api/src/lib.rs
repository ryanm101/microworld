//! Platform abstraction traits. Storage/Clock/RandomSource land alongside
//! their consumers in later tasks; `Transport` is the first.

mod transport;

pub use transport::{NetworkPacket, Transport, TransportError};
