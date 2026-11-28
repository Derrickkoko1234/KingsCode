//! PTY session management, 512 KiB scrollback ring buffer, coalesced output
//! streaming with credit backpressure, and process-group teardown.

pub mod manager;
pub mod ring_buffer;

pub use manager::{
    DEFAULT_INITIAL_CREDIT_BYTES, PtyAttachHandle, PtyError, PtyLifecycleUpdate, PtyManager,
    PtyMetadataUpdate, PtySessionConfig, PtySnapshot, PtySummary,
};
pub use ring_buffer::{SCROLLBACK_CAPACITY_BYTES, ScrollbackRingBuffer};
