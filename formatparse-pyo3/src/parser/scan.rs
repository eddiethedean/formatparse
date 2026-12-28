//! Shared cursor for search, eager scans and streaming scans.

use fancy_regex::{Captures, Regex};
use formatparse_core::FieldType;
use pyo3::prelude::*;
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct ScanCursor {
    retry_overlaps: bool,
    numeric_pair: Option<NumericPair>,
    position: usize,
    accepted_end: Option<usize>,
    candidate_end: usize,
}

struct NumericPair {
    first: usize,
    next: usize,
    exact: bool,
}

impl ScanCursor {
    pub(super) fn new(
        fields: &super::format_parser::CompiledFields,
        converters: Option<&HashMap<String, Py<PyAny>>>,
    ) -> Self {
        let numeric_pair = fields.repeated_fields.iter().find_map(|&(first, next)| {
            let spec = &fields.field_specs[first];
            (first == 0
                && matches!(
                    spec.field_type,
                    FieldType::Float | FieldType::GeneralNumber | FieldType::Scientific
                )
                && spec.regex_lookbehind.is_none()
                && !converters
                    .is_some_and(|m| m.contains_key(crate::types::conversion::converter_key(spec))))
            .then(|| NumericPair {
                first: fields.capture_indices[first],
                next: fields.capture_indices[next],
                exact: spec.original_type_char == Some('F'),
            })
        });
        Self {
            retry_overlaps: !fields.repeated_fields.is_empty(),
            numeric_pair,
            ..Self::default()
        }
    }

    /// Retry a failed repeated field inside the rejected match. Ordinary
    /// fields (especially padded text) retain their boundaries.
    pub(super) fn next<'t>(
        &mut self,
        regex: &Regex,
        text: &'t str,
    ) -> PyResult<Option<Captures<'t, str>>> {
        while self.position <= text.len() {
            let Some(captures) = regex
                .captures_from_pos(text, self.position)
                .map_err(crate::error::fancy_regex_match_error)?
            else {
                return Ok(None);
            };
            let full = captures.get(0).ok_or_else(|| {
                pyo3::exceptions::PyRuntimeError::new_err("regex match missing capture group 0")
            })?;
            self.position = if self.retry_overlaps || full.start() == full.end() {
                let skip = self.numeric_pair.as_ref().and_then(|pair| {
                    let left = captures.get(pair.first)?;
                    let right = captures.get(pair.next)?;
                    if left.start() != full.start() || left.end() >= right.start() {
                        return None;
                    }
                    decimal_suffix_start(left.as_str(), right.as_str(), pair.exact)
                });
                full.start()
                    + skip.unwrap_or_else(|| {
                        text[full.start()..]
                            .chars()
                            .next()
                            .map_or(1, char::len_utf8)
                    })
            } else {
                full.end()
            };
            // As in captures_iter, omit an empty match immediately following
            // a nonempty match. At end of input the cursor moves past len().
            if full.start() == full.end() && self.accepted_end == Some(full.end()) {
                continue;
            }
            self.candidate_end = full.end();
            return Ok(Some(captures));
        }
        Ok(None)
    }

    pub(super) fn accept(&mut self) {
        self.accepted_end = Some(self.candidate_end);
        self.position = self.position.max(self.candidate_end);
    }
}

fn split_exponent(number: &str) -> Option<(&str, i64)> {
    match number.split_once(['e', 'E']) {
        Some((mantissa, exponent)) => Some((mantissa, exponent.parse().ok()?)),
        None => Some((number, 0)),
    }
}

// Decimal point position relative to the first significant digit. For
// example, 12.0 has width 2 and 0.012 has width -1.
fn decimal_width(number: &str, exact: bool) -> Option<i64> {
    let (mantissa, exponent) = split_exponent(number)?;
    let point = mantissa.find('.').unwrap_or(mantissa.len());
    let zeros = mantissa
        .bytes()
        .filter(|&b| b != b'.')
        .position(|b| b != b'0');
    let width = match zeros {
        Some(n) => (point as i64 - n as i64).saturating_add(exponent),
        None => i64::MIN,
    };
    // Binary floats round very small inputs to zero and very large ones
    // to infinity. Include the transition digits in the retry window.
    Some(if exact { width } else { width.clamp(-324, 310) })
}

/// Dropping a significant integer digit reduces the magnitude by at least
/// one power of ten. Skip impossible suffixes instead of reconverting a long
/// number at every digit. Leave a digit either way for float rounding.
fn decimal_suffix_start(left: &str, right: &str, exact: bool) -> Option<usize> {
    // Decimal also accepts Unicode digits. Byte counts and ASCII zero
    // trimming are only valid for the ASCII forms.
    if !left.is_ascii() || !right.is_ascii() {
        return None;
    }
    let spaces = left.len() - left.trim_start().len();
    if spaces > 0 {
        return Some(spaces);
    }
    let (mantissa, exponent) = split_exponent(left.trim_end())?;
    let digits = mantissa.split('.').next()?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let target = right.trim().trim_start_matches(['+', '-']);
    if target.eq_ignore_ascii_case("nan") || target.eq_ignore_ascii_case("inf") {
        // A digit suffix cannot introduce a NaN or increase a magnitude.
        return Some(digits.len());
    }
    let width = decimal_width(target, exact)?
        .saturating_sub(exponent)
        .max(0);
    if digits.len() as i64 + 1 < width {
        return Some(digits.len());
    }
    // Keep leading zeros on the earliest viable suffix. Once that suffix
    // fails, dropping just its zeros cannot change the value.
    let mut start = digits.len().saturating_sub(width as usize + 1).max(1);
    while start > 1 && digits.as_bytes()[start - 1] == b'0' {
        start -= 1;
    }
    Some(start.max(digits.len() - digits.trim_start_matches('0').len()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::FormatParser;

    #[test]
    fn rejected_numbers_take_bounded_retries() {
        Python::initialize();
        Python::attach(|_| {
            for kind in ["F", "f", "g", "e"] {
                let parser = FormatParser::new(&format!("{{x:{kind}}}|{{x:{kind}}}")).unwrap();
                for tail in [".0|2.0", ".0e+1|2.0e+2", ".0|nan"] {
                    if kind == "e" && !tail.contains('e') {
                        continue;
                    }
                    let text = "1".repeat(4000) + tail;
                    let mut cursor = ScanCursor::new(&parser.fields, None);
                    let mut attempts = 0;
                    while cursor
                        .next(parser.get_search_regex(true), &text)
                        .unwrap()
                        .is_some()
                    {
                        attempts += 1;
                        assert!(attempts <= 8, "retried every digit for {kind} with {tail}");
                    }
                    assert!(attempts > 0);
                }
            }
        });
    }
}
