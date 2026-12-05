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
    format!(
        "{head}\n... ({} bytes omitted) ...\n{tail}",
        tail_start - head_end
    )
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
}
