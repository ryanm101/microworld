//! Platform abstraction traits. Clock/RandomSource land alongside their
//! consumers in later tasks; `Transport` and `Storage` are built.

mod storage;
mod transport;

pub use storage::{Storage, StorageError};
pub use transport::{NetworkPacket, Transport, TransportError};
