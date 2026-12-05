//! Canonical RPC envelopes, domain types, events, and TypeScript codegen
//! shared between the KingsCode Rust daemon, desktop shell, and web client.

pub mod automation;
pub mod bots;
pub mod domain;
pub mod envelope;
pub mod events;
pub mod export;
pub mod rpc;
pub mod usage;

/// Wire protocol version negotiated during WebSocket authentication.
pub const PROTOCOL_VERSION: u32 = 1;

pub use automation::*;
pub use bots::*;
pub use domain::*;
pub use envelope::*;
pub use events::*;
pub use rpc::*;
pub use usage::*;
