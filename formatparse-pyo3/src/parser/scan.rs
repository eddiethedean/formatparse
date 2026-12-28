//! Shared cursor for search, eager scans and streaming scans.

use super::matching::{match_with_captures, values_equal, CapturedMatchContext};
use super::raw_match::convert_value_raw;
use crate::match_rs::{Evaluation, Match};
use crate::result::ParseResult;
use crate::types::conversion::converter_key;
use crate::unicode_offsets::ByteCharIndexCursor;
use fancy_regex::{Captures, Regex};
use formatparse_core::FieldType;
use pyo3::prelude::*;
use pyo3::types::PyDict;
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Default)]
pub(super) struct ScanCursor {
    retry_overlaps: bool,
    leading_pair: Option<LeadingPair>,
    position: usize,
    accepted_end: Option<usize>,
    candidate_end: usize,
    shared_text: Option<Arc<str>>,
    chain: Option<Py<PyDict>>,
    chain_start: usize,
    previous_boundary: Option<usize>,
}

struct LeadingPair {
    first: usize,
    next: usize,
    kind: PairKind,
}

enum PairKind {
    Word,
    Integer,
    Number { exact: bool },
}

impl ScanCursor {
    pub(super) fn new(
        fields: &super::format_parser::CompiledFields,
        converters: Option<&HashMap<String, Py<PyAny>>>,
    ) -> Self {
        let leading_pair = fields.repeated_fields.iter().find_map(|&(first, next)| {
            let spec = &fields.field_specs[first];
            if first != 0
                || spec.regex_lookbehind.is_some()
                || converters.is_some_and(|m| m.contains_key(converter_key(spec)))
            {
                return None;
            }
            let kind = match spec.field_type {
                FieldType::Word | FieldType::Letters => PairKind::Word,
                FieldType::Integer
                    if matches!(spec.original_type_char, Some('d' | 'i') | None)
                        && spec.width.is_none() =>
                {
                    PairKind::Integer
                }
                FieldType::Float | FieldType::GeneralNumber | FieldType::Scientific
                    if spec.decimal_padding().is_none() =>
                {
                    PairKind::Number {
                        exact: spec.original_type_char == Some('F'),
                    }
                }
                _ => return None,
            };
            Some(LeadingPair {
                first: fields.capture_indices[first],
                next: fields.capture_indices[next],
                kind,
            })
        });
        Self {
            retry_overlaps: !fields.repeated_fields.is_empty(),
            leading_pair,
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
                let skip = self.leading_pair.as_ref().and_then(|pair| {
                    let left = captures.get(pair.first)?;
                    let right = captures.get(pair.next)?;
                    // A fixed digit prefix shifts together with the first capture.
                    let prefix = &text[full.start()..left.start()];
                    if !prefix.is_empty()
                        && (!left.as_str().is_ascii()
                            || !prefix.bytes().all(|b| b.is_ascii_digit()))
                    {
                        return None;
                    }
                    let (a, b) = (left.as_str(), right.as_str());
                    match pair.kind {
                        PairKind::Word if prefix.is_empty() && left.end() < right.start() => {
                            // The only equal suffix has the same byte length.
                            Some(if a.len() > b.len() && a.ends_with(b) {
                                a.len() - b.len()
                            } else {
                                a.len()
                            })
                        }
                        PairKind::Integer
                            if left.end() < right.start()
                                && !b.contains(['x', 'X', 'o', 'O', 'b', 'B']) =>
                        {
                            decimal_suffix_start(a, b, true)
                        }
                        PairKind::Number { exact }
                            if left.end() < right.start() || a.contains('.') =>
                        {
                            decimal_suffix_start(a, b, exact)
                        }
                        _ => None,
                    }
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

    /// Repeated fields may compare differently at evaluation time. Prefer a
    /// built-in match for the provisional span, retaining the original start
    /// so an override can choose an earlier overlapping candidate.
    pub(super) fn resolve(
        &mut self,
        captures: Captures<'_, str>,
        regex: &Arc<Regex>,
        text: &str,
        ctx: &CapturedMatchContext<'_>,
        search: bool,
    ) -> PyResult<Option<Py<PyAny>>> {
        if !self.retry_overlaps || matches!(ctx.evaluation, Evaluation::Eager) {
            return match_with_captures(&captures, ctx);
        }
        let first = captures.get(0).expect("checked by next");
        let mut span = (first.start(), first.end());
        if builtin_mismatch(&captures, ctx) {
            while let Some(other) = self.next(regex, text)? {
                let full = other.get(0).expect("checked by next");
                if !search && full.start() >= first.end() {
                    break;
                }
                if !builtin_mismatch(&other, ctx) {
                    span = (full.start(), full.end());
                    break;
                }
            }
            // Only the raw match owns input. Its provisional replacement
            // may extend into a later match needed by another converter.
            self.candidate_end = first.end();
            self.position = first.end().max(next_char(text, first.start()));
        }
        if !search {
            // A retry can start before the repeated field, including in
            // patterns whose first capture is an unrelated prefix.
            let connected = if let Some(boundary) = self.previous_boundary {
                regex
                    .find_from_pos(text, boundary)
                    .map_err(crate::error::fancy_regex_match_error)?
                    .is_some_and(|m| m.start() < first.start() && m.end() > first.start())
            } else {
                false
            };
            if !connected {
                self.chain = Some(PyDict::new(ctx.py).unbind());
                self.chain_start = first.start();
            }
            self.previous_boundary = ctx
                .fields
                .capture(&captures, 0)
                .map(|m| m.end())
                .filter(|&end| end > first.start() && end < first.end());
        }
        let scan = DeferredScan {
            chain_start: self.chain_start,
            text: self
                .shared_text
                .get_or_insert_with(|| Arc::from(text))
                .clone(),
            regex: regex.clone(),
            start: first.start(),
            selected: (span != (first.start(), first.end())).then_some(span),
            limit: if search {
                text.len().saturating_add(1)
            } else {
                first.end().max(next_char(text, first.start()))
            },
        };
        let raw = Match::deferred_scan(ctx, (first.start(), first.end()), scan);
        Ok(Some(ctx.evaluation.wrap_scan(
            ctx.py,
            raw,
            self.chain.as_ref(),
        )?))
    }

    pub(super) fn accept(&mut self) {
        self.accepted_end = Some(self.candidate_end);
        self.position = self.position.max(self.candidate_end);
    }
}

/// No user code is called while selecting a provisional match.
fn builtin_mismatch(captures: &Captures<'_, str>, ctx: &CapturedMatchContext<'_>) -> bool {
    for &(first, next) in &ctx.fields.repeated_fields {
        let spec = &ctx.fields.field_specs[first];
        if ctx.custom_converters.contains_key(converter_key(spec)) {
            continue;
        }
        let raw = |i| {
            let value = ctx.fields.capture(captures, i)?;
            convert_value_raw(&ctx.fields.field_specs[i], value.as_str()).ok()
        };
        if let (Some(a), Some(b)) = (raw(first), raw(next)) {
            if matches!(values_equal(&a, &b), Ok(false)) {
                return true;
            }
        }
    }
    false
}

fn next_char(text: &str, start: usize) -> usize {
    start + text[start..].chars().next().map_or(1, char::len_utf8)
}

/// Each deferred item owns candidate starts within its original regex
/// match. A successful retry can end in a later item's range.
pub(crate) struct DeferredScan {
    text: Arc<str>,
    regex: Arc<Regex>,
    chain_start: usize,
    start: usize,
    selected: Option<(usize, usize)>,
    limit: usize,
}

impl DeferredScan {
    // Normalize the disjoint raw spans with the streaming Unicode cursor.
    // Only then apply the provisional displacement, which may overlap.
    pub(crate) fn provisional_span(&self, raw: (usize, usize)) -> (usize, usize) {
        let Some((start, end)) = self.selected else {
            return raw;
        };
        let offset = raw.0 + self.text[self.start..start].chars().count();
        (offset, offset + self.text[start..end].chars().count())
    }

    fn resolve_window(
        &self,
        ctx: &CapturedMatchContext<'_>,
        cursor: &mut ScanCursor,
        limit: usize,
    ) -> PyResult<Py<PyAny>> {
        if cursor.position >= limit {
            return Ok(ctx.py.None());
        }
        while cursor.position < limit {
            let Some(caps) = cursor.next(&self.regex, &self.text)? else {
                break;
            };
            if caps.get(0).expect("checked by next").start() >= limit {
                break;
            }
            if let Some(result) = match_with_captures(&caps, ctx)? {
                cursor.accept();
                return Ok(result);
            }
        }
        // A failed lookahead must not skip a subsequent independent item.
        cursor.position = limit;
        Ok(ctx.py.None())
    }

    pub(crate) fn evaluate(
        &self,
        ctx: &CapturedMatchContext<'_>,
        start_char: usize,
        state: Option<&Bound<'_, PyDict>>,
    ) -> PyResult<Py<PyAny>> {
        let result = self.evaluate_bytes(ctx, state)?;
        if !result.is_none(ctx.py) {
            let mut offsets = ByteCharIndexCursor::at(self.start, start_char);
            result
                .bind(ctx.py)
                .cast::<ParseResult>()?
                .borrow_mut()
                .spans_as_char_indices_with_cursor(&self.text, &mut offsets);
        }
        Ok(result)
    }

    fn evaluate_bytes(
        &self,
        ctx: &CapturedMatchContext<'_>,
        state: Option<&Bound<'_, PyDict>>,
    ) -> PyResult<Py<PyAny>> {
        let mut cursor = ScanCursor::new(ctx.fields, Some(ctx.custom_converters));
        let Some(state) = state else {
            cursor.position = self.start;
            return self.resolve_window(ctx, &mut cursor, self.limit);
        };
        // For out-of-order access, retain the skipped results in Python
        // until requested. Directly evaluated results are never cached.
        if let Some(pending) = state.get_item(self.start)? {
            state.del_item(self.start)?;
            return Ok(pending.unbind());
        }
        let (mut raw, position) = state
            .get_item("progress")?
            .map(|x| x.extract::<(usize, usize)>())
            .transpose()?
            .unwrap_or((self.chain_start, self.chain_start));
        if raw > self.start {
            // A fresh evaluation reruns just this item's converters. Only
            // a retry crossing a raw boundary changes the starting offset.
            cursor.position = state
                .get_item(("resume", self.start))?
                .map(|x| x.extract::<usize>())
                .transpose()?
                .unwrap_or(self.start);
            return self.resolve_window(ctx, &mut cursor, self.limit);
        }
        cursor.position = position;
        while raw < self.start {
            let Some(m) = self
                .regex
                .find_from_pos(self.text.as_ref(), raw)
                .map_err(crate::error::fancy_regex_match_error)?
            else {
                break;
            };
            if m.start() >= self.start {
                break;
            }
            raw = m.end().max(next_char(&self.text, m.start()));
            let prior = self.advance(ctx, state, &mut cursor, m.start(), raw)?;
            state.set_item(m.start(), prior)?;
        }
        self.advance(ctx, state, &mut cursor, self.start, self.limit)
    }

    fn advance(
        &self,
        ctx: &CapturedMatchContext<'_>,
        state: &Bound<'_, PyDict>,
        cursor: &mut ScanCursor,
        start: usize,
        limit: usize,
    ) -> PyResult<Py<PyAny>> {
        if cursor.position > start {
            state.set_item(("resume", start), cursor.position)?;
        } else {
            cursor.position = start;
        }
        let result = self.resolve_window(ctx, cursor, limit)?;
        state.set_item("progress", (limit, cursor.position))?;
        Ok(result)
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
    if !left.is_ascii() || !right.is_ascii() {
        // Match Decimal's Unicode digit semantics. Perform the arithmetic
        // in characters and translate the chosen position back to bytes.
        return Python::attach(|py| {
            let decimal = py.import("unicodedata").ok()?.getattr("decimal").ok()?;
            let mut cache = HashMap::new();
            let mut normalize = |s: &str| -> Option<String> {
                s.chars()
                    .map(|c| {
                        if c.is_ascii() {
                            return Some(c);
                        }
                        if c.is_whitespace() {
                            return Some(' ');
                        }
                        if let Some(&digit) = cache.get(&c) {
                            return Some(digit);
                        }
                        let n: u32 = decimal.call1((c,)).ok()?.extract().ok()?;
                        let digit = char::from_digit(n, 10)?;
                        cache.insert(c, digit);
                        Some(digit)
                    })
                    .collect()
            };
            let skip = decimal_suffix_start(&normalize(left)?, &normalize(right)?, exact)?;
            Some(left.char_indices().nth(skip).map_or(left.len(), |(i, _)| i))
        });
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
    let target = right.trim().trim_start_matches(['+', '-']).trim_start();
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
            for (pattern, digit, tail) in [
                ("{x:d}|{x:d}", "0", "1|2"),
                ("{x:w}|{x:w}", "a", "|b"),
                ("{x:F}|{x:F}", "١", ".0|٢.٠"),
                ("{x:F}{x:F}", "1", ".02.0"),
                ("1{x:F}|{x:F}", "1", ".0|2.0"),
                ("{x:F}|{x:F}", "1", ".0|2.0"),
                ("{x:f}|{x:f}", "1", ".0|nan"),
                ("{x:g}|{x:g}", "1", ".0e+1|2.0e+2"),
                ("{x:e}|{x:e}", "1", ".0e+1|2.0e+2"),
            ] {
                let parser = FormatParser::new(pattern).unwrap();
                let text = digit.repeat(4000) + tail;
                let mut cursor = ScanCursor::new(&parser.fields, None);
                let mut attempts = 0;
                while cursor
                    .next(parser.get_search_regex(true), &text)
                    .unwrap()
                    .is_some()
                {
                    attempts += 1;
                    assert!(attempts <= 8, "retried every character for {pattern}");
                }
                assert!(attempts > 0);
            }
        });
    }
}
