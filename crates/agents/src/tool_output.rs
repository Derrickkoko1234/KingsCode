//! Shared handling of tool output given back to a model.

/// Keeps the first and last halves of `text` when it is longer than `max_bytes`.
pub(crate) fn truncate_middle(text: String, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text;
    }
    let half = max_bytes / 2;
    let mut head_end = half;
    while !text.is_char_boundary(head_end) {
        head_end -= 1;
    }
    let mut tail_start = text.len() - half;
    while !text.is_char_boundary(tail_start) {
        tail_start += 1;
    }
    let (head, _) = text.split_at(head_end);
    let (_, tail) = text.split_at(tail_start);
    middle_omitted(head, tail_start - head_end, tail)
}

/// `head` and `tail` joined by the marker [`truncate_middle`] puts in place of what it cut.
fn middle_omitted(head: &str, omitted: usize, tail: &str) -> String {
    format!("{head}\n... ({omitted} bytes omitted) ...\n{tail}")
}

/// The first char boundary of `text` at or after `index` (its length past the end).
fn ceil_char_boundary(text: &str, index: usize) -> usize {
    let mut index = index;
    while index < text.len() && !text.is_char_boundary(index) {
        index += 1;
    }
    index.min(text.len())
}

/// The last char boundary of `text` at or before `index`.
fn floor_char_boundary(text: &str, index: usize) -> usize {
    let mut index = index.min(text.len());
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

/// Output streamed in pieces, kept within about twice `max_bytes` however long it gets.
/// [`StreamedOutput::finish`] returns exactly what [`truncate_middle`] would make of the whole
/// output: only the head and tail it keeps are held, plus a count of the bytes in between.
#[derive(Debug, Clone)]
pub(crate) struct StreamedOutput {
    max_bytes: usize,
    /// Everything so far until the output passes `2 * max_bytes`; then the head
    /// `truncate_middle` keeps, fixed from there on.
    head: String,
    /// After the split: the most recent output, starting at a char boundary.
    tail: String,
    /// Bytes dropped between `head` and `tail`.
    dropped: usize,
    split: bool,
}

impl StreamedOutput {
    pub(crate) fn new(max_bytes: usize) -> Self {
        Self {
            max_bytes,
            head: String::new(),
            tail: String::new(),
            dropped: 0,
            split: false,
        }
    }

    pub(crate) fn push_str(&mut self, delta: &str) {
        let half = self.max_bytes / 2;
        if !self.split {
            self.head.push_str(delta);
            if self.head.len() <= self.max_bytes.saturating_mul(2) {
                return;
            }
            // Keep the head `truncate_middle` keeps, and the tail it would keep now.
            let head_end = floor_char_boundary(&self.head, half);
            let tail_start = ceil_char_boundary(&self.head, self.head.len().saturating_sub(half));
            self.tail = match self.head.get(tail_start..) {
                Some(tail) => tail.to_string(),
                None => String::new(),
            };
            self.dropped = tail_start.saturating_sub(head_end);
            self.head.truncate(head_end);
            self.head.shrink_to_fit();
            self.split = true;
            return;
        }
        self.tail.push_str(delta);
        if self.tail.len() > self.max_bytes {
            // The tail `truncate_middle` keeps only ever starts later than this cut.
            let cut = ceil_char_boundary(&self.tail, self.tail.len().saturating_sub(half));
            self.tail.drain(..cut);
            self.dropped += cut;
        }
    }

    /// What `truncate_middle(whole output, max_bytes)` returns.
    pub(crate) fn finish(self) -> String {
        if !self.split {
            return truncate_middle(self.head, self.max_bytes);
        }
        let half = self.max_bytes / 2;
        let tail_start = ceil_char_boundary(&self.tail, self.tail.len().saturating_sub(half));
        let tail = match self.tail.get(tail_start..) {
            Some(tail) => tail,
            None => "",
        };
        middle_omitted(&self.head, self.dropped + tail_start, tail)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_middle_keeps_head_and_tail() {
        let text = format!("{}{}", "a".repeat(100), "b".repeat(100));
        let cut = truncate_middle(text, 40);
        assert!(cut.starts_with(&"a".repeat(20)));
        assert!(cut.ends_with(&"b".repeat(20)));
        assert!(cut.contains("160 bytes omitted"));
    }

    fn streamed(pieces: &[&str], max_bytes: usize) -> String {
        let mut output = StreamedOutput::new(max_bytes);
        for piece in pieces {
            output.push_str(piece);
        }
        output.finish()
    }

    #[test]
    fn streamed_output_matches_truncating_the_whole_output() {
        let pieces = [
            "héllo wörld ",
            "😀 emoji ",
            "ascii only ",
            "ünïcödé ",
            "end",
        ];
        for max_bytes in [8, 16, 40, 64, 1024] {
            for repeat in [1, 3, 20, 200] {
                let all: Vec<&str> = std::iter::repeat_n(pieces, repeat).flatten().collect();
                assert_eq!(
                    streamed(&all, max_bytes),
                    truncate_middle(all.concat(), max_bytes),
                    "max_bytes {max_bytes}, repeat {repeat}"
                );
            }
        }
    }

    #[test]
    fn streamed_output_stays_bounded_while_streaming() {
        let mut output = StreamedOutput::new(64);
        for _ in 0..10_000 {
            output.push_str("0123456789abcdef é😀\n");
            assert!(output.head.len() + output.tail.len() <= 64 * 2 + 32);
        }
        let finished = output.finish();
        assert!(finished.contains("bytes omitted"));
        assert!(finished.ends_with("é😀\n"));
    }

    #[test]
    fn streamed_output_under_the_limit_is_unchanged() {
        assert_eq!(streamed(&["short ", "output"], 64), "short output");
        assert_eq!(streamed(&[], 64), "");
    }
}
