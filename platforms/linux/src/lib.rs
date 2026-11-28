//! Linux platform implementations of the `platform-api` traits.

mod transport;

pub use transport::{UdpTransport, MAX_UDP_PAYLOAD};
