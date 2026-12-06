//! PTY session management, 512 KiB scrollback ring buffer, coalesced output
//! streaming with credit backpressure, and process-group teardown.

pub mod manager;
pub mod ring_buffer;

pub use manager::{
    ATTACHED_OUTPUT_CHANNEL_CAPACITY, DEFAULT_INITIAL_CREDIT_BYTES, INACTIVE_SESSION_IDLE_TTL,
    MAX_INACTIVE_SESSIONS, OBSERVER_OUTPUT_CHANNEL_CAPACITY, PtyAttachHandle, PtyError,
    PtyLifecycleUpdate, PtyManager, PtyMetadataUpdate, PtySessionConfig, PtySnapshot, PtySummary,
};
pub use ring_buffer::{SCROLLBACK_CAPACITY_BYTES, ScrollbackRingBuffer};
