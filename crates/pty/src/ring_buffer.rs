//! Bounded byte ring buffer for terminal scrollback replay.
//!
//! When output exceeds capacity and wraps, snapshot alignment advances past any
//! leading UTF-8 continuation bytes (`10xxxxxx`) and prepends an ANSI SGR reset
//! (`\x1b[0m`) so partially evicted multi-byte characters or color attributes
//! never corrupt the replaying terminal emulator.

use std::collections::VecDeque;

/// Maximum retained PTY output history per session (512 KiB).
pub const SCROLLBACK_CAPACITY_BYTES: usize = 512 * 1024;

/// Bounded byte ring buffer retaining the most recent terminal output.
#[derive(Debug)]
pub struct ScrollbackRingBuffer {
    buf: VecDeque<u8>,
    capacity: usize,
    wrapped: bool,
}

impl ScrollbackRingBuffer {
    /// Creates a new ring buffer with `capacity` byte limit.
    pub fn new(capacity: usize) -> Self {
        Self {
            buf: VecDeque::with_capacity(capacity.min(64 * 1024)),
            capacity,
            wrapped: false,
        }
    }

    /// Appends raw PTY output bytes, evicting the oldest bytes when full.
    pub fn push(&mut self, data: &[u8]) {
        if self.capacity == 0 || data.is_empty() {
            return;
        }
        if data.len() >= self.capacity {
            let offset = data.len().saturating_sub(self.capacity);
            if let Some(tail) = data.get(offset..) {
                self.buf.clear();
                self.buf.extend(tail.iter().copied());
                self.wrapped = true;
            }
            return;
        }

        let new_len = self.buf.len().saturating_add(data.len());
        if new_len > self.capacity {
            let overflow = new_len.saturating_sub(self.capacity);
            for _ in 0..overflow {
                let _ = self.buf.pop_front();
            }
            self.wrapped = true;
        }
        self.buf.extend(data.iter().copied());
    }

    /// Clears all buffered scrollback and resets the wrap marker.
    pub fn clear(&mut self) {
        self.buf.clear();
        self.wrapped = false;
    }

    /// Returns a coherent scrollback snapshot. If the buffer wrapped, aligns to
    /// the first non-continuation UTF-8 byte and prepends `\x1b[0m`.
    pub fn snapshot_bytes(&self) -> Vec<u8> {
        self.snapshot_with_max_bytes(self.capacity)
    }

    /// Returns up to `max_bytes` of recent coherent scrollback.
    pub fn snapshot_with_max_bytes(&self, max_bytes: usize) -> Vec<u8> {
        if self.buf.is_empty() || max_bytes == 0 {
            return Vec::new();
        }

        let (head, tail) = self.buf.as_slices();
        let mut raw = Vec::with_capacity(self.buf.len());
        raw.extend_from_slice(head);
        raw.extend_from_slice(tail);

        let truncated = raw.len() > max_bytes;
        let base_start = if truncated {
            raw.len().saturating_sub(max_bytes)
        } else {
            0
        };

        let mut start = base_start;
        if self.wrapped || truncated {
            while let Some(&byte) = raw.get(start) {
                if (byte & 0b1100_0000) != 0b1000_0000 {
                    break;
                }
                start = start.saturating_add(1);
            }
            let slice = match raw.get(start..) {
                Some(s) => s,
                None => &[],
            };
            let mut out = Vec::with_capacity(4 + slice.len());
            out.extend_from_slice(b"\x1b[0m");
            out.extend_from_slice(slice);
            out
        } else {
            raw
        }
    }

    /// Returns whether older bytes have been evicted due to capacity.
    pub fn has_wrapped(&self) -> bool {
        self.wrapped
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_writes_replay_verbatim_without_sgr_prefix() {
        let mut rb = ScrollbackRingBuffer::new(1024);
        rb.push(b"hello ");
        rb.push(b"world");
        assert!(!rb.has_wrapped());
        assert_eq!(rb.snapshot_bytes(), b"hello world");
    }

    #[test]
    fn wrap_aligns_utf8_boundary_and_prepends_sgr_reset() {
        let mut rb = ScrollbackRingBuffer::new(8);
        // "aaaa" (4 bytes) + "😀" (4 bytes) + "zz" (2 bytes) => overflows first 2 bytes,
        // leaving 8 bytes; push slightly uneven so we cut mid-emoji:
        // "aaa" (3) + "😀" (4) + "bcde" (4) = 11 bytes => overflows 3 bytes -> cuts right
        // before/into multibyte depending on exact len:
        // Let's push "aa" (2) + "😀" (4, at indices 2..6) + "xyz1" (4, indices 6..10) = 10 bytes.
        // Capacity 7 retains indices 3..10: starts at 1st continuation byte of "😀" (indices 3,4,5).
        let mut rb2 = ScrollbackRingBuffer::new(7);
        let mut input = Vec::new();
        input.extend_from_slice(b"aa");
        input.extend_from_slice("😀".as_bytes());
        input.extend_from_slice(b"xyz1");
        rb2.push(&input);
        assert!(rb2.has_wrapped());
        let snap = rb2.snapshot_bytes();
        assert!(snap.starts_with(b"\x1b[0m"));
        assert_eq!(snap.get(4..), Some(b"xyz1".as_slice()));

        rb.push(b"clear");
        rb.clear();
        assert!(!rb.has_wrapped());
        assert!(rb.snapshot_bytes().is_empty());
    }
}
