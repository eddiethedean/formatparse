//! Shared cursor for search, eager scans and streaming scans.

use super::matching::{match_with_captures, values_equal, CapturedMatchContext};
use super::raw_match::convert_value_raw;
use crate::match_rs::{Evaluation, Match};
use crate::result::ParseResult;
use crate::types::builtin_convert::{
    decimal_fill, decimal_text, is_plain_integer, parse_integer_text, trim_decimal_start,
};
use crate::types::conversion::converter_key;
use crate::unicode_offsets::ByteCharIndexCursor;
use fancy_regex::{Captures, Regex};
use formatparse_core::{FieldSpec, FieldType};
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
    chain_start: usize,
    overlap_end: usize,
}

struct LeadingPair {
    first: usize,
    next: usize,
    kind: PairKind,
}

enum PairKind {
    Word,
    Integer {
        left_fill: Option<char>,
        right_spec: Box<FieldSpec>,
    },
    Number {
        exact: bool,
        left_pad: Option<(char, char)>,
        right_pad: Option<(char, char)>,
    },
}

// Plain width is a formatting minimum. Zero padding and width/precision
// pairs can bound the digit run and move the following capture on a retry.
fn unbounded_decimal_integer(spec: &FieldSpec) -> bool {
    matches!(spec.original_type_char, Some('d' | 'i') | None)
        && (spec.width.is_none() || (!spec.zero_pad && spec.precision.is_none()))
}

fn integer_fill(spec: &FieldSpec) -> Option<char> {
    spec.fill.filter(|_| spec.alignment == Some('='))
}

// A literal word prefix moves by the same number of characters as the
// capture. Its byte width may change under case folding (e.g. K and K).
fn word_shift(prefix: &str, capture: &str, skip: usize) -> Option<usize> {
    if prefix.is_empty() {
        return Some(skip);
    }
    if !prefix.chars().all(|c| c.is_alphanumeric() || c == '_') {
        return None;
    }
    let count = capture[..skip].chars().count();
    Some(
        prefix
            .chars()
            .chain(capture.chars())
            .take(count)
            .map(char::len_utf8)
            .sum(),
    )
}

impl ScanCursor {
    pub(super) fn new(
        fields: &super::format_parser::CompiledFields,
        converters: Option<&HashMap<String, Py<PyAny>>>,
    ) -> PyResult<Self> {
        if fields.has_optional_parent {
            return Err(pyo3::exceptions::PyValueError::new_err(
                "An optional dictionary parent can only be omitted in whole-string matching. \
                 Scans require the complete layout.",
            ));
        }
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
                FieldType::Integer if unbounded_decimal_integer(spec) => PairKind::Integer {
                    left_fill: integer_fill(spec),
                    right_spec: Box::new(fields.field_specs[next].clone()),
                },
                FieldType::Float | FieldType::GeneralNumber | FieldType::Scientific => {
                    PairKind::Number {
                        exact: spec.original_type_char == Some('F'),
                        left_pad: spec.decimal_padding(),
                        right_pad: fields.field_specs[next].decimal_padding(),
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
        Ok(Self {
            retry_overlaps: !fields.repeated_fields.is_empty(),
            leading_pair,
            ..Self::default()
        })
    }

    /// Use the same start positions for find_from_pos and captures_from_pos.
    /// In particular, a custom \G assertion sees the position after an empty hit.
    fn advance_empty(&mut self, text: &str, start: usize) -> bool {
        self.position = next_char(text, start);
        // Omit an empty match immediately following a nonempty match.
        self.accepted_end != Some(start)
    }

    pub(super) fn count_without_captures(mut self, regex: &Regex, text: &str) -> PyResult<usize> {
        let mut count = 0;
        while self.position <= text.len() {
            let Some(hit) = regex
                .find_from_pos(text, self.position)
                .map_err(crate::error::fancy_regex_match_error)?
            else {
                break;
            };
            if hit.start() == hit.end() && !self.advance_empty(text, hit.start()) {
                continue;
            }
            self.candidate_end = hit.end();
            self.accept();
            count += 1;
        }
        Ok(count)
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
            if full.start() == full.end() {
                if !self.advance_empty(text, full.start()) {
                    continue;
                }
            } else if self.retry_overlaps {
                let skip = self.leading_pair.as_ref().and_then(|pair| {
                    let left = captures.get(pair.first)?;
                    let right = captures.get(pair.next)?;
                    let prefix = &text[full.start()..left.start()];
                    let (a, b) = (left.as_str(), right.as_str());
                    if matches!(pair.kind, PairKind::Word) {
                        // The only equal suffix of a greedy word has the
                        // same length as the second capture.
                        let skip = if a.len() > b.len() && a.ends_with(b) {
                            a.len() - b.len()
                        } else {
                            a.len()
                        };
                        return word_shift(prefix, a, skip);
                    }
                    // A fixed digit prefix shifts together with the first capture.
                    if !prefix.is_empty()
                        && (!left.as_str().is_ascii()
                            || !prefix.bytes().all(|b| b.is_ascii_digit()))
                    {
                        return None;
                    }
                    match pair.kind {
                        PairKind::Integer {
                            left_fill,
                            ref right_spec,
                        } => integer_suffix_start(a, b, &text[left.end()..], left_fill, right_spec),
                        PairKind::Number {
                            exact,
                            left_pad,
                            right_pad,
                        } if left.end() < right.start()
                            || a.contains('.')
                            || a.bytes().all(|c| c.is_ascii_digit()) =>
                        {
                            if left_pad.is_none() && right_pad.is_none() {
                                return decimal_suffix_start(a, b, exact);
                            }
                            // Use conversion's padding rules. Retry at the
                            // intact token before skipping any of its digits.
                            let token = decimal_text(left_pad, a);
                            if !a.starts_with(&token) {
                                return a.find(&token);
                            }
                            decimal_suffix_start(&token, &decimal_text(right_pad, b), exact)
                        }
                        _ => None,
                    }
                });
                self.position = match skip {
                    Some(n) if n > 0 => full.start() + n,
                    _ => next_char(text, full.start()),
                };
            } else {
                self.position = full.end();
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
        stream: Option<&Bound<'_, PyDict>>,
    ) -> PyResult<Option<Py<PyAny>>> {
        if !self.retry_overlaps || matches!(ctx.evaluation, Evaluation::Eager(_)) {
            return match_with_captures(&captures, ctx);
        }
        let first = captures.get(0).expect("checked by next");
        let mut span = (first.start(), first.end());
        let mut chain = None;
        let limit = if let Some(stream) = stream {
            let (limit, farthest) = window_bounds(regex, text, &captures, ctx)?;
            // Keep the chain on the Python stream so an override can safely
            // refer back to its iterator even on runtimes without tp_traverse.
            let current = match stream.get_item("chain")? {
                Some(previous) if self.overlap_end > first.start() => {
                    previous.cast_into::<PyDict>()?
                }
                _ => {
                    let new = PyDict::new(ctx.py);
                    stream.set_item("chain", &new)?;
                    self.chain_start = first.start();
                    new
                }
            };
            chain = Some(current.unbind());
            self.overlap_end = self.overlap_end.max(farthest);
            limit
        } else {
            text.len().saturating_add(1)
        };
        if builtin_mismatch(&captures, ctx) {
            while let Some(other) = self.next(regex, text)? {
                let full = other.get(0).expect("checked by next");
                if full.start() >= limit {
                    break;
                }
                if !builtin_mismatch(&other, ctx) {
                    span = (full.start(), full.end());
                    break;
                }
            }
        }
        // Normalize disjoint windows. A provisional match can extend past
        // the boundary, but its converter may later select a shorter one.
        let raw = (first.start(), first.end().min(limit));
        self.candidate_end = raw.1;
        self.position = limit;
        let scan = DeferredScan {
            chain_start: self.chain_start,
            text: self
                .shared_text
                .get_or_insert_with(|| Arc::from(text))
                .clone(),
            regex: regex.clone(),
            start: first.start(),
            selected: (span != raw).then_some(span),
            limit,
        };
        let raw = Match::deferred_scan(ctx, raw, scan);
        Ok(Some(ctx.evaluation.wrap_scan(
            ctx.py,
            raw,
            chain.as_ref().map(|chain| (chain, first.start())),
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
            convert_value_raw(
                &ctx.fields.field_specs[i],
                value.as_str(),
                ctx.case_sensitive,
            )
            .ok()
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

/// Dropping part of an unbounded leading word or decimal digit run
/// leaves the regex end unchanged. A fixed ASCII digit prefix moves with
/// the first numeric capture. Bounded fields need each possible start.
fn probe_start(caps: &Captures<'_, str>, ctx: &CapturedMatchContext<'_>) -> usize {
    let full = caps.get(0).expect("matched regex");
    let next = next_char(full.as_str(), 0) + full.start();
    let Some(first) = ctx.fields.capture(caps, 0) else {
        return next;
    };
    let prefix = &full.as_str()[..first.start() - full.start()];
    let spec = &ctx.fields.field_specs[0];
    if matches!(spec.field_type, FieldType::Word | FieldType::Letters) {
        return word_shift(prefix, first.as_str(), first.as_str().len())
            .map_or(next, |skip| next.max(full.start() + skip));
    }
    if !prefix.is_empty()
        && (!first.as_str().is_ascii() || !prefix.bytes().all(|b| b.is_ascii_digit()))
    {
        return next;
    }
    match spec.field_type {
        FieldType::Integer if !unbounded_decimal_integer(spec) => next,
        FieldType::Integer
        | FieldType::Float
        | FieldType::Scientific
        | FieldType::GeneralNumber => {
            // Probe the last character of an unbounded run too. It may
            // introduce a radix prefix or double as the numeric sign.
            let token = first.as_str();
            let padding = spec
                .decimal_padding()
                .or_else(|| integer_fill(spec).map(|c| ('=', c)));
            let rest = match padding {
                Some(('>' | '^' | '=', fill)) if token.starts_with(decimal_fill(fill)) => {
                    trim_decimal_start(token, fill)
                }
                None if token.starts_with([' ', '\t']) => token.trim_start_matches([' ', '\t']),
                _ => token.trim_start_matches(char::is_numeric),
            };
            let run = &token[..token.len() - rest.len()];
            run.char_indices()
                .next_back()
                .map_or(next, |(i, _)| next.max(full.start() + i))
        }
        _ => next,
    }
}

/// End each window at the earliest possible finish so it can contain
/// at most one accepted start. The farthest finish tells us which later
/// windows depend on this one. Neither decision calls a converter.
fn window_bounds(
    regex: &Regex,
    text: &str,
    first: &Captures<'_, str>,
    ctx: &CapturedMatchContext<'_>,
) -> PyResult<(usize, usize)> {
    let full = first.get(0).expect("matched regex");
    let mut start = probe_start(first, ctx);
    let mut limit = full.end().max(next_char(text, full.start()));
    let mut end = limit;
    while start < limit {
        let Some(caps) = regex
            .captures_from_pos(text, start)
            .map_err(crate::error::fancy_regex_match_error)?
        else {
            break;
        };
        let m = caps.get(0).expect("matched regex");
        if m.start() >= limit {
            break;
        }
        end = end.max(m.end());
        limit = limit.min(m.end().max(next_char(text, m.start())));
        start = probe_start(&caps, ctx);
    }
    Ok((limit, end))
}

/// Each deferred item owns a disjoint range of candidate starts.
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
        state: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<Py<PyAny>> {
        let result = self.evaluate_bytes(ctx, state).map_err(|err| {
            // A search with pos stores only the selected slice, whereas
            // start_char refers to the original input.
            let offset = start_char.checked_sub(self.text[..self.start].chars().count());
            ctx.evaluation.annotate(err, &self.text, offset)
        })?;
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
        state: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<Py<PyAny>> {
        let mut cursor = ScanCursor::new(ctx.fields, Some(ctx.custom_converters))?;
        let Some(state) = state else {
            cursor.position = self.start;
            return self.resolve_window(ctx, &mut cursor, self.limit);
        };
        let (mut raw, position) = state
            .getattr("progress")?
            .extract::<Option<(usize, usize)>>()?
            .unwrap_or((self.chain_start, self.chain_start));
        if raw > self.start {
            let window = state
                .call_method1("window", (self.start,))?
                .cast_into::<PyDict>()?;
            if let Some(pending) = window.get_item("pending")? {
                window.del_item("pending")?;
                if !pending.is_none() {
                    pending
                        .cast::<ParseResult>()?
                        .borrow_mut()
                        .restore_values(&window)?;
                }
                return Ok(pending.unbind());
            }
            cursor.position = window
                .get_item("resume")?
                .map(|x| x.extract::<usize>())
                .transpose()?
                .unwrap_or(self.start);
            return self.resolve_window(ctx, &mut cursor, self.limit);
        }
        cursor.position = position;
        while raw < self.start {
            let Some(caps) = self
                .regex
                .captures_from_pos(self.text.as_ref(), raw)
                .map_err(crate::error::fancy_regex_match_error)?
            else {
                break;
            };
            let m = caps.get(0).expect("matched regex");
            if m.start() >= self.start {
                break;
            }
            raw = window_bounds(&self.regex, &self.text, &caps, ctx)?.0;
            self.advance(ctx, state, &mut cursor, m.start(), raw)?;
        }
        self.advance(ctx, state, &mut cursor, self.start, self.limit)
    }

    fn advance(
        &self,
        ctx: &CapturedMatchContext<'_>,
        state: &Bound<'_, PyAny>,
        cursor: &mut ScanCursor,
        start: usize,
        limit: usize,
    ) -> PyResult<Py<PyAny>> {
        let position = start.max(cursor.position);
        cursor.position = position;
        let result = self.resolve_window(ctx, cursor, limit)?;
        if position > start || start != self.start {
            let window = state.call_method1("window", (start,))?;
            if let Ok(window) = window.cast::<PyDict>() {
                if position > start {
                    window.set_item("resume", position)?;
                }
                if start != self.start {
                    if !result.is_none(ctx.py) {
                        result
                            .bind(ctx.py)
                            .cast::<ParseResult>()?
                            .borrow_mut()
                            .park_values(window)?;
                    }
                    window.set_item("pending", &result)?;
                }
            }
        }
        state.setattr("progress", (limit, cursor.position))?;
        Ok(result)
    }
}

fn integer_suffix_start(
    left: &str,
    right: &str,
    rest: &str,
    left_fill: Option<char>,
    right_spec: &FieldSpec,
) -> Option<usize> {
    let right_fill = integer_fill(right_spec);
    // Shortening an initial fill run preserves the token. An interior
    // fill digit can become padding on a retry, changing the value.
    let mut limit = left.len();
    if let Some(fill) = left_fill.filter(|&c| c != '0') {
        if left.starts_with(fill) {
            return Some(left.len() - left.trim_start_matches(fill).len());
        }
        if let Some(index) = left.find(fill) {
            limit = index;
        }
    }
    // Compare the actual target width after removing sign-aware padding
    // and converting radix prefixes, just as for the final capture.
    let decimal;
    let target = if right_fill.is_some() || right.contains(['x', 'X', 'o', 'O', 'b', 'B']) {
        decimal = parse_integer_text(right_spec, right, false)
            .ok()?
            .to_string();
        decimal.as_str()
    } else {
        right
    };
    let skip = decimal_suffix_start(left, target, true)?.min(limit);
    // A final zero can combine with a separator to start a new token.
    if left.ends_with('0') && rest.starts_with(['x', 'X', 'o', 'O', 'b', 'B']) {
        return Some(skip.min((left.len() - 1).max(1)));
    }
    Some(skip)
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

pub(super) fn normalize_decimal_digits<const N: usize>(inputs: [&str; N]) -> Option<[String; N]> {
    Python::attach(|py| {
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
        let mut normalized = inputs.map(|_| String::new());
        for (input, output) in inputs.into_iter().zip(&mut normalized) {
            *output = normalize(input)?;
        }
        Some(normalized)
    })
}

/// Compare exact numeric spellings without constructing Python Decimals or
/// rounding through a binary float. The regex already validated both tokens.
pub(super) fn decimal_equal(left: &str, right: &str) -> bool {
    if !left.is_ascii() || !right.is_ascii() {
        return normalize_decimal_digits([left, right]).is_some_and(|[a, b]| decimal_equal(&a, &b));
    }
    fn parts(s: &str) -> Option<(bool, i64, String)> {
        let s = s.trim();
        let unsigned = s.trim_start_matches(['+', '-']);
        let (mantissa, _) = split_exponent(unsigned)?;
        let digits = mantissa.replace('.', "");
        let significant = digits.trim_matches('0');
        if significant.is_empty() {
            return Some((false, 0, String::new()));
        }
        Some((
            s.starts_with('-'),
            decimal_width(unsigned, true)?,
            significant.to_ascii_lowercase(),
        ))
    }
    matches!((parts(left), parts(right)), (Some(a), Some(b)) if a == b)
}

/// Dropping a significant integer digit reduces the magnitude by at least
/// one power of ten. Skip impossible suffixes instead of reconverting a long
/// number at every digit. Leave a digit either way for float rounding.
fn decimal_suffix_start(left: &str, right: &str, exact: bool) -> Option<usize> {
    if !left.is_ascii() || !right.is_ascii() {
        // Match Decimal's Unicode digit semantics. Perform the arithmetic
        // in characters and translate the chosen position back to bytes.
        let [a, b] = normalize_decimal_digits([left, right])?;
        let skip = decimal_suffix_start(&a, &b, exact)?;
        return Some(left.char_indices().nth(skip).map_or(left.len(), |(i, _)| i));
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
    // A plain g/G integer can have more significant digits than f64 can hold.
    let width = decimal_width(target, exact || is_plain_integer(target))?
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
    fn deferred_probe_skips_stable_runs() {
        Python::initialize();
        Python::attach(|py| {
            for (pattern, text, expected) in [
                ("a{x:w}{x:w}", "a".repeat(4000) + "b", 3999),
                ("{x:1=8d}|{x:1=8d}", "1".repeat(4000) + "2|3", 3999),
                ("{x:.0F}{x:.0F}", "0".repeat(4000) + "12", 4000),
                ("{x:g}{x:g}", "0".repeat(4000) + "12", 4000),
                ("1{x:F}|{x:F}", "1".repeat(4000) + ".0|2.0", 3998),
                ("{x:X>8F}|{x:X>8F}", "x".repeat(4000) + "1.0|2.0", 3999),
                (
                    "{x:K>8F}|{x:K>8F}",
                    "K".repeat(4000) + "1.0|2.0",
                    3999 * "K".len(),
                ),
            ] {
                let parser = FormatParser::new(pattern).unwrap();
                let ctx = CapturedMatchContext {
                    pattern,
                    case_sensitive: false,
                    fields: &parser.fields,
                    py,
                    custom_converters: &HashMap::new(),
                    evaluation: &Evaluation::Eager(Default::default()),
                };
                let caps = parser
                    .get_search_regex(false)
                    .captures(text.as_str())
                    .unwrap()
                    .unwrap();
                assert_eq!(probe_start(&caps, &ctx), expected, "{pattern}");
            }
        });
    }

    #[test]
    fn rejected_numbers_take_bounded_retries() {
        Python::initialize();
        Python::attach(|_| {
            for (pattern, digit, tail) in [
                ("{x:.0F}{x:.0F}", "0", "12"),
                ("{x:g}{x:g}", "0", "12"),
                ("a{x:w}{x:w}", "a", "b"),
                ("猫{x:w}{x:w}", "猫", "b"),
                ("{x:1=8d}|{x:1=8d}", "1", "2|3"),
                ("{x:1=8d}|{x:1=8d}", "0", "12|3"),
                ("{x:*=8d}|{x:*=8d}", "*", "12|3"),
                ("{x:d}|{x:d}", "0", "1|2"),
                ("{x:d}{x:d}", "0", "12"),
                ("{x:w}{x:w}", "a", "b"),
                ("{x:l}{x:l}", "a", "b"),
                ("{x:d}|{x:*=8d}", "0", "1|****2"),
                ("{x:d}|{x:d}", "0", "1|0x2"),
                ("{x:d}|{x:d}", "0", "1|0o2"),
                ("{x:d}|{x:d}", "0", "1|0b10"),
                ("{x:8d}|{x:8d}", "0", "1|2"),
                ("{x:>8F}|{x:>8F}", "0", "1.0|2.0"),
                ("{x:>8F}|{x:>8F}", "1", ".0|    2.0"),
                ("{x:*>8F}|{x:*>8F}", "*", "1.0|*****2.0"),
                ("{x:*<8F}|{x:*<8F}", "1", ".0*****|2.0*****"),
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
                let mut cursor = ScanCursor::new(&parser.fields, None).unwrap();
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
