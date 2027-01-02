//! Map Python str character indices to UTF-8 byte offsets and back.

use crate::field_spans::FieldSpans;

/// Number of Unicode scalar values in `s` (same as Python `len(s)`).
pub(crate) fn char_len(s: &str) -> usize {
    s.chars().count()
}

/// Byte offset at the start of the character at `char_index`, or `s.len()` when
/// `char_index == char_len(s)`. Returns `None` when `char_index > char_len(s)`.
pub(crate) fn char_index_to_byte_start(s: &str, char_index: usize) -> Option<usize> {
    let n = char_len(s);
    if char_index > n {
        return None;
    }
    if char_index == n {
        return Some(s.len());
    }
    if char_index == 0 {
        return Some(0);
    }
    s.char_indices()
        .nth(char_index)
        .map(|(byte_idx, _)| byte_idx)
}

/// Exclusive end: byte offset of the character at `char_index`, or `s.len()` when
/// `char_index == char_len(s)`.
pub(crate) fn char_index_to_byte_end(s: &str, char_index: usize) -> Option<usize> {
    char_index_to_byte_start(s, char_index)
}

/// Resolve Python `pos` / `endpos` (character indices) to a UTF-8 byte range.
/// Returns `None` when the range is invalid or empty.
pub(crate) fn search_byte_range(
    s: &str,
    pos: usize,
    endpos: Option<usize>,
) -> Option<(usize, usize)> {
    let char_count = char_len(s);
    if pos > char_count {
        return None;
    }
    let end_char = endpos.unwrap_or(char_count);
    if end_char > char_count || end_char < pos {
        return None;
    }
    let byte_start = char_index_to_byte_start(s, pos)?;
    let byte_end = char_index_to_byte_end(s, end_char)?;
    if byte_end < byte_start {
        return None;
    }
    Some((byte_start, byte_end))
}

/// Incremental mapping for non-overlapping result streams.
///
/// Each call converts offsets at or after the previous call's final byte
/// offset. This lets findall paths traverse the source once without storing
/// an index proportional to the input length.
#[derive(Default)]
pub(crate) struct ByteCharIndexCursor {
    byte_offset: usize,
    char_index: usize,
}

impl ByteCharIndexCursor {
    pub(crate) fn at(byte_offset: usize, char_index: usize) -> Self {
        Self {
            byte_offset,
            char_index,
        }
    }

    fn convert_targets(&mut self, s: &str, targets: &mut [(usize, &mut usize)]) {
        if targets.is_empty() {
            return;
        }

        targets.sort_unstable_by_key(|(byte_offset, _)| *byte_offset);
        for (byte_offset, target) in targets {
            assert!(
                *byte_offset >= self.byte_offset,
                "streamed regex spans must be non-overlapping and ordered"
            );
            let segment = s
                .get(self.byte_offset..*byte_offset)
                .expect("regex byte offsets must be UTF-8 character boundaries");
            self.char_index += segment.chars().count();
            self.byte_offset = *byte_offset;
            **target = self.char_index;
        }
    }
}

/// Convert a result's full-match and field spans together.
pub(crate) fn spans_as_char_indices(
    s: &str,
    span: &mut (usize, usize),
    field_spans: &mut FieldSpans,
) {
    if s.is_ascii() {
        return;
    }
    spans_as_char_indices_with_cursor(s, span, field_spans, &mut ByteCharIndexCursor::default());
}

/// Convert a full-match and field spans through a stream cursor.
pub(crate) fn spans_as_char_indices_with_cursor(
    s: &str,
    span: &mut (usize, usize),
    field_spans: &mut FieldSpans,
    cursor: &mut ByteCharIndexCursor,
) {
    convert_spans(s, span, field_spans.groups_mut(), cursor);
}

pub(crate) fn convert_spans<'a>(
    s: &str,
    span: &mut (usize, usize),
    groups: impl ExactSizeIterator<Item = impl IntoIterator<Item = &'a mut (usize, usize)>>,
    cursor: &mut ByteCharIndexCursor,
) {
    let mut targets = Vec::with_capacity(2 + groups.len() * 2);
    targets.push((span.0, &mut span.0));
    targets.push((span.1, &mut span.1));
    for field_span in groups.flatten() {
        targets.push((field_span.0, &mut field_span.0));
        targets.push((field_span.1, &mut field_span.1));
    }
    cursor.convert_targets(s, &mut targets);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named_spans<const N: usize>(entries: [(String, (usize, usize)); N]) -> FieldSpans {
        let mut fields = FieldSpans::default();
        for (key, span) in entries {
            fields.record(key, span, false);
        }
        fields
    }

    #[test]
    fn rocket_ab_range() {
        let s = "🚀ab value=42";
        assert_eq!(char_len(s), 12);
        assert_eq!(char_index_to_byte_start(s, 0), Some(0));
        assert_eq!(char_index_to_byte_start(s, 1), Some(4)); // 'a'
        assert_eq!(search_byte_range(s, 1, None), Some((4, s.len())));
    }

    #[test]
    fn converts_many_offsets_including_empty_and_repeated_spans() {
        let s = "é雪🚀e\u{301}";
        let mut span = (0, 12);
        let mut fields = named_spans([
            ("empty".to_string(), (2, 2)),
            ("rocket".to_string(), (5, 9)),
            ("combining".to_string(), (9, 12)),
        ]);
        spans_as_char_indices(s, &mut span, &mut fields);
        assert_eq!(span, (0, 5));
        assert_eq!(fields.occurrences("empty")[0], (1, 1));
        assert_eq!(fields.occurrences("rocket")[0], (2, 3));
        assert_eq!(fields.occurrences("combining")[0], (3, 5));
    }

    #[test]
    fn cursor_advances_across_ordered_results_and_unicode_gaps() {
        let s = "éx 🚀y";
        let mut cursor = ByteCharIndexCursor::default();
        let mut first_span = (2, 3);
        let mut first_fields = named_spans([("value".to_string(), (2, 3))]);
        spans_as_char_indices_with_cursor(s, &mut first_span, &mut first_fields, &mut cursor);
        let mut second_span = (8, 9);
        let mut second_fields = named_spans([("value".to_string(), (8, 9))]);
        spans_as_char_indices_with_cursor(s, &mut second_span, &mut second_fields, &mut cursor);
        assert_eq!(first_span, (1, 2));
        assert_eq!(first_fields.occurrences("value")[0], (1, 2));
        assert_eq!(second_span, (4, 5));
        assert_eq!(second_fields.occurrences("value")[0], (4, 5));
    }

    #[test]
    fn ascii_offsets_are_unchanged() {
        let mut span = (0, 6);
        let mut fields = named_spans([("value".to_string(), (2, 5))]);
        spans_as_char_indices("ascii!", &mut span, &mut fields);
        assert_eq!(span, (0, 6));
        assert_eq!(fields.occurrences("value")[0], (2, 5));
    }

    #[test]
    #[should_panic(expected = "regex byte offsets must be UTF-8 character boundaries")]
    fn rejects_offsets_inside_a_utf8_character() {
        let mut span = (1, 2);
        let mut fields = FieldSpans::default();
        spans_as_char_indices("éx", &mut span, &mut fields);
    }
}
