//! Bounded byte ring buffer for terminal scrollback replay.
//!
//! When output exceeds capacity and wraps, snapshot alignment advances past any
//! leading UTF-8 continuation bytes (`10xxxxxx`) and prepends an ANSI SGR reset
//! (`\x1b[0m`) so partially evicted multi-byte characters or color attributes
//! never corrupt the replaying terminal emulator.

use std::collections::VecDeque;

/// Maximum retained PTY output history per session (512 KiB).
pub const SCROLLBACK_CAPACITY_BYTES: usize = 512 * 1024;
const SGR_RESET_PREFIX: &[u8] = b"\x1b[0m";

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
            self.buf.drain(..overflow);
            self.wrapped = true;
        }
        self.buf.extend(data.iter().copied());
    }

    /// Clears all buffered scrollback, releases retained capacity, and resets the wrap marker.
    pub fn clear(&mut self) {
        self.buf.clear();
        self.buf.shrink_to_fit();
        self.wrapped = false;
    }

    /// Returns a coherent scrollback snapshot. If the buffer wrapped, aligns to
    /// the first non-continuation UTF-8 byte and prepends `\x1b[0m`.
    pub fn snapshot_bytes(&self) -> Vec<u8> {
        self.snapshot_with_max_bytes(self.capacity)
    }

    /// Returns up to `max_bytes` of recent coherent scrollback (plus the 4-byte
    /// `\x1b[0m` SGR reset prefix when the buffer wrapped or was truncated).
    pub fn snapshot_with_max_bytes(&self, max_bytes: usize) -> Vec<u8> {
        let len = self.buf.len();
        if len == 0 || max_bytes == 0 {
            return Vec::new();
        }

        let truncated = len > max_bytes;
        let base_start = if truncated {
            len.saturating_sub(max_bytes)
        } else {
            0
        };

        let needs_sgr_reset = self.wrapped || truncated;
        let mut start = base_start;
        if needs_sgr_reset {
            while let Some(&byte) = self.buf.get(start) {
                if (byte & 0b1100_0000) != 0b1000_0000 {
                    break;
                }
                start = start.saturating_add(1);
            }
        }

        let payload_len = len.saturating_sub(start);
        let prefix: &[u8] = if needs_sgr_reset {
            SGR_RESET_PREFIX
        } else {
            b""
        };
        let mut out = Vec::with_capacity(prefix.len().saturating_add(payload_len));
        if !prefix.is_empty() {
            out.extend_from_slice(prefix);
        }

        let (head, tail) = self.buf.as_slices();
        if start < head.len() {
            if let Some(head_slice) = head.get(start..) {
                out.extend_from_slice(head_slice);
            }
            out.extend_from_slice(tail);
        } else if let Some(tail_slice) = tail.get(start.saturating_sub(head.len())..) {
            out.extend_from_slice(tail_slice);
        }

        out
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

    #[test]
    fn overflow_drops_oldest_bytes_across_multiple_pushes() {
        let mut rb = ScrollbackRingBuffer::new(10);
        rb.push(b"012345");
        assert!(!rb.has_wrapped());
        rb.push(b"6789");
        assert!(!rb.has_wrapped());
        assert_eq!(rb.snapshot_bytes(), b"0123456789");

        // Overflow by 3 bytes: drops "012", retains "3456789abc".
        rb.push(b"abc");
        assert!(rb.has_wrapped());
        assert_eq!(rb.snapshot_bytes(), b"\x1b[0m3456789abc");

        // Overflow by 5 more bytes: drops "34567", retains "89abcDEFGH".
        rb.push(b"DEFGH");
        assert_eq!(rb.snapshot_bytes(), b"\x1b[0m89abcDEFGH");

        // Single push larger than capacity retains only the last `capacity` bytes.
        rb.push(b"0123456789XYZ");
        assert_eq!(rb.snapshot_bytes(), b"\x1b[0m3456789XYZ");
    }

    #[test]
    fn snapshot_tail_for_smaller_equal_and_larger_max_bytes() {
        let mut rb = ScrollbackRingBuffer::new(32);
        rb.push(b"abcdefghij"); // 10 bytes, unwrapped

        // max_bytes == 0 returns empty
        let zero = rb.snapshot_with_max_bytes(0);
        assert!(zero.is_empty());
        assert_eq!(zero.capacity(), 0);

        // max_bytes < len: truncated tail with SGR reset prefix
        let smaller = rb.snapshot_with_max_bytes(4);
        assert_eq!(smaller, b"\x1b[0mghij");
        assert!(smaller.capacity() <= 4 + SGR_RESET_PREFIX.len());

        // max_bytes == len: verbatim without SGR reset prefix
        let equal = rb.snapshot_with_max_bytes(10);
        assert_eq!(equal, b"abcdefghij");
        assert!(equal.capacity() <= 10);

        // max_bytes > len: verbatim without SGR reset prefix, capacity bounded by len <= max_bytes
        let larger = rb.snapshot_with_max_bytes(24);
        assert_eq!(larger, b"abcdefghij");
        assert!(larger.capacity() <= 24);
        assert_eq!(larger.capacity(), 10);
    }

    #[test]
    fn snapshot_across_wrapped_two_slices_preserves_order_and_utf8_alignment() {
        let mut rb = ScrollbackRingBuffer::new(16);
        // Push until VecDeque wraps internally into two non-empty slices.
        rb.push(b"0123456789abcdef");
        rb.push(b"GHIJKL");
        let (head, tail) = rb.buf.as_slices();
        assert!(
            !head.is_empty() && !tail.is_empty(),
            "expected VecDeque to wrap into two non-empty slices"
        );
        // Expected retained 16 bytes: "6789abcdefGHIJKL"
        assert_eq!(rb.snapshot_bytes(), b"\x1b[0m6789abcdefGHIJKL");

        // Tail range starting in `head` and spanning into `tail` (max_bytes > tail.len()).
        let span_both = rb.snapshot_with_max_bytes(tail.len().saturating_add(3));
        let expected_start = 16usize.saturating_sub(tail.len().saturating_add(3));
        let full = b"6789abcdefGHIJKL";
        let mut expected_both = SGR_RESET_PREFIX.to_vec();
        if let Some(slice) = full.get(expected_start..) {
            expected_both.extend_from_slice(slice);
        }
        assert_eq!(span_both, expected_both);

        // Tail range wholly inside `tail` (max_bytes < tail.len()).
        let tail_only_len = tail.len().saturating_sub(1).max(1);
        let in_tail = rb.snapshot_with_max_bytes(tail_only_len);
        let mut expected_tail = SGR_RESET_PREFIX.to_vec();
        if let Some(slice) = full.get(16usize.saturating_sub(tail_only_len)..) {
            expected_tail.extend_from_slice(slice);
        }
        assert_eq!(in_tail, expected_tail);

        // UTF-8 boundary truncation when cutting mid-character across wrapped slices.
        let mut rb_utf8 = ScrollbackRingBuffer::new(16);
        rb_utf8.push(b"0123456789ab");
        rb_utf8.push("😀".as_bytes());
        rb_utf8.push(b"XY"); // drains 2 bytes -> wraps into two slices
        // Retained 16 bytes: "23456789ab" (10) + "😀" (4) + "XY" (2)
        // max_bytes = 5 lands inside continuation bytes of "😀" (3 continuation bytes + "XY")
        let aligned = rb_utf8.snapshot_with_max_bytes(5);
        assert_eq!(aligned, b"\x1b[0mXY");
        assert!(aligned.capacity() <= 5 + SGR_RESET_PREFIX.len());
    }

    #[test]
    fn snapshot_capacity_stays_bounded_by_max_bytes_not_buffer_len() {
        let mut rb = ScrollbackRingBuffer::new(64 * 1024);
        let chunk = vec![b'x'; 64 * 1024];
        rb.push(&chunk);

        // Request a small tail from a 64 KiB buffer: allocation must be sized to the
        // requested tail (plus SGR reset prefix), never the full 64 KiB buffer.
        let max_bytes = 128;
        let snap = rb.snapshot_with_max_bytes(max_bytes);
        assert_eq!(snap.len(), max_bytes + SGR_RESET_PREFIX.len());
        assert_eq!(snap.capacity(), max_bytes + SGR_RESET_PREFIX.len());

        // Unwrapped buffer with max_bytes >= len: capacity never exceeds max_bytes.
        let mut unwrapped = ScrollbackRingBuffer::new(64 * 1024);
        unwrapped.push(&vec![b'y'; 512]);
        let exact = unwrapped.snapshot_with_max_bytes(512);
        assert_eq!(exact.len(), 512);
        assert!(exact.capacity() <= 512);
    }
}
