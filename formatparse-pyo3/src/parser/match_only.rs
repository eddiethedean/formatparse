//! Structural matching. Only inspect captures that can rule out a regex hit.

use super::format_parser::{CompiledFields, Converters, FieldKey};
use super::matching::LayoutMatch;
use super::optional::OptionalFields;
use super::scan::ScanCursor;
use super::FormatParser;
use crate::error::fancy_regex_match_error;
use crate::types::builtin_convert::{convert_builtin_scalar, ConvertOutcome, ConvertedScalar};
use crate::types::conversion::{converter_key, validate_alignment_precision_for_capture};
use fancy_regex::Captures;
use formatparse_core::parser::pattern::field_specs_match_for_repeat;
use formatparse_core::{FieldSpec, FieldType};
use pyo3::PyResult;
use std::collections::BTreeMap;

impl FormatParser {
    fn needs_field_checks(&self) -> bool {
        !self.fields.repeated_fields.is_empty()
            || !self.fields.aliases.is_empty()
            || !self.fields.dictionary_conflicts.is_empty()
            || !self.fields.checked_fields.is_empty()
    }

    pub(super) fn needs_capture_checks(&self) -> bool {
        self.needs_field_checks()
            || self
                .optional
                .as_ref()
                .is_some_and(|o| o.has_dictionary_roots())
    }

    pub(super) fn matches_full(
        &self,
        string: &str,
        case_sensitive: bool,
        converters: Option<&Converters>,
    ) -> PyResult<bool> {
        let optional = self.optional.as_deref();
        let regex = self.full_regex(case_sensitive);
        let matched = if self.matches_empty_defaults(string) {
            self.fields.paths_compatible(optional)
        } else if self.needs_capture_checks() {
            match regex.captures(string).map_err(fancy_regex_match_error)? {
                Some(caps) => self.accepts_structure(
                    &caps,
                    string,
                    self.capture_remainder,
                    optional,
                    case_sensitive,
                    converters,
                )?,
                None => false,
            }
        } else {
            regex.is_match(string).map_err(fancy_regex_match_error)?
        };
        let Some(layouts) = optional.filter(|_| !matched) else {
            return Ok(matched);
        };
        // Preserve layout ordering, dictionary conflicts and the search limit.
        let found = layouts.try_shorter(self, string, case_sensitive, |candidate, matched| {
            let valid = match matched {
                LayoutMatch::EmptyDefaultStrings => candidate.fields.paths_compatible(optional),
                LayoutMatch::Regex(caps) => candidate.accepts_structure(
                    &caps,
                    string,
                    candidate.capture_remainder,
                    optional,
                    case_sensitive,
                    converters,
                )?,
            };
            Ok(valid.then_some(()))
        })?;
        Ok(found.is_some())
    }

    pub(super) fn count_structural(
        &self,
        string: &str,
        case_sensitive: bool,
        converters: Option<&Converters>,
    ) -> PyResult<usize> {
        let regex = self.get_search_regex(case_sensitive);
        // Search uses the original layout, even for optional fields.
        if !self.needs_field_checks() {
            return ScanCursor::count_without_captures(regex, string);
        }
        let mut cursor = ScanCursor::new(&self.fields, converters);
        let mut count = 0;
        while let Some(captures) = cursor.next(regex, string)? {
            if self.accepts_structure(&captures, string, false, None, case_sensitive, converters)? {
                cursor.accept();
                count += 1;
            }
        }
        Ok(count)
    }

    fn accepts_structure(
        &self,
        captures: &Captures<'_, str>,
        string: &str,
        capture_remainder: bool,
        optional: Option<&OptionalFields>,
        case_sensitive: bool,
        converters: Option<&Converters>,
    ) -> PyResult<bool> {
        let fields = &self.fields;
        let capture = |i| fields.capture_text(captures, i, string, capture_remainder);
        if let Some(layouts) = optional {
            if let Err(conflict) = layouts.check_dictionary_roots(fields, capture) {
                if fields.rejects_optional_layout(capture, converters) {
                    return Ok(false);
                }
                return Err(conflict);
            }
        }
        for &i in &fields.checked_fields {
            let Some(text) = capture(i) else { continue };
            if !validate_alignment_precision_for_capture(&fields.field_specs[i], text) {
                return Ok(false);
            }
            if let Some(child) = &fields.nested_parsers[i] {
                if !child.matches_full(text, case_sensitive, converters)? {
                    return Ok(false);
                }
            }
        }
        // Optional roots are omitted or diagnosed by check_dictionary_roots
        // during full matching. Search treats them as regular captures.
        if !fields.paths_compatible(optional) {
            return Ok(false);
        }
        for &(first, next) in fields.repeated_fields.iter().chain(&fields.aliases) {
            // Optional roots are either omitted or reported as conflicts by
            // check_dictionary_roots. They never supply a value for equality.
            if optional.is_some_and(|o| {
                o.contains(&fields.field_names[first]) || o.contains(&fields.field_names[next])
            }) {
                continue;
            }
            // Skip only fragments of the same date. An independent alias
            // still has to agree with the complete group in either order.
            if fields.strftime_leader[first].is_some() || fields.strftime_leader[next].is_some() {
                if fields.strftime_leader[first] != fields.strftime_leader[next]
                    && !dates_equal(captures, (fields, 0, first), (fields, 0, next))
                {
                    return Ok(false);
                }
                continue;
            }
            let (Some(a), Some(b)) = (capture(first), capture(next)) else {
                continue;
            };
            let equal = match (&fields.nested_parsers[first], &fields.nested_parsers[next]) {
                // Only bracket insertion compares child results by their
                // contents. Flat insertion compares distinct result objects.
                (Some(_), Some(_)) if !fields.has_nested_dict_fields[next] => false,
                (Some(left), Some(right)) => nested_equal(
                    captures,
                    (left, fields.capture_indices[first]),
                    (right, fields.capture_indices[next]),
                    converters,
                ),
                (None, None) => scalar_equal(
                    &fields.field_specs[first],
                    a,
                    &fields.field_specs[next],
                    b,
                    converters,
                    true,
                ),
                _ => false,
            };
            if !equal {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

impl CompiledFields {
    // Only needed on a conflicting layout. Mirror OptionalFields::accepts:
    // alignment and repeated built-in scalar checks precede root errors,
    // whereas aliases, nested results and custom values are checked later.
    fn rejects_optional_layout<'a>(
        &self,
        capture: impl Fn(usize) -> Option<&'a str>,
        converters: Option<&Converters>,
    ) -> bool {
        let builtin = |i: usize| {
            let spec = &self.field_specs[i];
            if converters.is_some_and(|m| m.contains_key(converter_key(spec))) {
                return None;
            }
            match convert_builtin_scalar(spec, capture(i)?) {
                ConvertOutcome::Ok(value) => Some(value),
                _ => None,
            }
        };
        self.checked_fields.iter().any(|&i| {
            capture(i).is_some_and(|text| {
                !validate_alignment_precision_for_capture(&self.field_specs[i], text)
            })
        }) || self.repeated_fields.iter().any(|&(i, j)| {
            matches!((builtin(i), builtin(j)), (Some(a), Some(b)) if !builtin_equal(&a, &b, true))
        })
    }

    // Empty default layouts have no regex captures, but required paths
    // still create dictionaries. Empty optional roots are omitted.
    fn paths_compatible(&self, optional: Option<&OptionalFields>) -> bool {
        self.dictionary_conflicts
            .iter()
            .all(|&i| optional.is_some_and(|o| o.contains(&self.field_names[i])))
    }
}

impl FormatParser {
    fn value_indices(&self) -> &[(FieldKey, usize)] {
        self.fields.value_indices.get_or_init(|| {
            let mut position = 0;
            let mut indices = BTreeMap::new();
            for (i, name) in self.fields.field_names.iter().enumerate() {
                let key = match name {
                    Some(name) => FieldKey::Named(super::parse_field_path(name)),
                    None => {
                        let key = FieldKey::Positional(position);
                        position += 1;
                        key
                    }
                };
                // A valid optional root cannot replace a required alias:
                // it must be empty when both names refer to the same key.
                if self.optional.as_ref().is_some_and(|o| o.contains(name)) {
                    indices.entry(key).or_insert(i);
                } else {
                    indices.insert(key, i);
                }
            }
            // Sorted paths put a parent immediately before its descendants.
            // A later bracket insertion replaces the parent scalar with a
            // dictionary, so only its leaves belong to the resulting value.
            let mut leaves = Vec::with_capacity(indices.len());
            for (key, i) in indices {
                if let (Some((FieldKey::Named(parent), _)), FieldKey::Named(path)) =
                    (leaves.last(), &key)
                {
                    if path.starts_with(parent) {
                        leaves.pop();
                    }
                }
                leaves.push((key, i));
            }
            leaves
        })
    }
}

// Compare the embedded captures directly. Their literal separators, padding
// and source offsets are not part of a child's named or positional values.
fn nested_equal(
    captures: &Captures<'_, str>,
    (left_parser, lbase): (&FormatParser, usize),
    (right_parser, rbase): (&FormatParser, usize),
    converters: Option<&Converters>,
) -> bool {
    let (left, right) = (&left_parser.fields, &right_parser.fields);
    let equal = |i: usize, j: usize| {
        if left.strftime_leader[i].is_some() || right.strftime_leader[j].is_some() {
            return dates_equal(captures, (left, lbase, i), (right, rbase, j));
        }
        match (&left.nested_parsers[i], &right.nested_parsers[j]) {
            (Some(a), Some(b)) => nested_equal(
                captures,
                (a, lbase + left.capture_indices[i]),
                (b, rbase + right.capture_indices[j]),
                converters,
            ),
            (None, None) => match (
                left.capture_at(captures, i, lbase),
                right.capture_at(captures, j, rbase),
            ) {
                (Some(a), Some(b)) => scalar_equal(
                    &left.field_specs[i],
                    a.as_str(),
                    &right.field_specs[j],
                    b.as_str(),
                    converters,
                    false,
                ),
                (None, None) => true,
                _ => false,
            },
            _ => false,
        }
    };
    if left_parser.optional.is_none()
        && right_parser.optional.is_none()
        && !left
            .has_nested_dict_fields
            .iter()
            .any(|&bracketed| bracketed)
        && left.field_names == right.field_names
    {
        return (0..left.field_count).all(|i| equal(i, i));
    }
    // Filter per match, keeping required empty strings as actual values.
    let present = |parser: &FormatParser, base: usize, i: usize| {
        !parser.optional.as_ref().is_some_and(|o| {
            o.contains(&parser.fields.field_names[i])
                && parser
                    .fields
                    .capture_at(captures, i, base)
                    .is_some_and(|m| m.as_str().is_empty())
        })
    };
    let a = left_parser
        .value_indices()
        .iter()
        .filter(|(_, i)| present(left_parser, lbase, *i));
    let mut b = right_parser
        .value_indices()
        .iter()
        .filter(|(_, j)| present(right_parser, rbase, *j));
    for (key, i) in a {
        if !b
            .next()
            .is_some_and(|(other, j)| key == other && equal(*i, *j))
        {
            return false;
        }
    }
    b.next().is_none()
}

// Compare directive text without constructing or validating calendar values.
// Separators can differ between a single field and its split counterpart.
pub(super) struct DateParts {
    regex: regex::Regex,
    compact: Option<regex::Regex>,
    codes: Vec<char>,
}

impl DateParts {
    fn new(format: &str) -> Option<Self> {
        let mut pattern = String::from(r"(?is)\A");
        let mut preferred = pattern.clone();
        let mut codes = Vec::new();
        let mut chars = format.chars();
        while let Some(c) = chars.next() {
            if c != '%' {
                let literal = regex::escape(&c.to_string());
                pattern.push_str(&literal);
                preferred.push_str(&literal);
                continue;
            }
            let code = chars.next()?;
            if code == '%' {
                pattern.push('%');
                preferred.push('%');
                continue;
            }
            codes.push(code);
            let fragment = formatparse_core::strftime_to_regex(&format!("%{code}"));
            // Prefer strptime's month/day boundaries for adjacent digits
            // (229 = February 29). Fall back to the structural regex when
            // the input is out of range: matching never validates a date.
            let bounded = match code {
                'm' => r"1[0-2]|0?[1-9]",
                'd' => r"3[01]|[12][0-9]|0?[1-9]",
                _ => &fragment,
            };
            pattern.push_str(&format!("({fragment})"));
            preferred.push_str(&format!("({bounded})"));
        }
        pattern.push_str(r"\z");
        preferred.push_str(r"\z");
        let compact = if format.contains("%m%d") || format.contains("%d%m") {
            regex::Regex::new(&preferred).ok()
        } else {
            None
        };
        Some(Self {
            regex: regex::Regex::new(&pattern).ok()?,
            compact,
            codes,
        })
    }
}

fn dates_equal(
    captures: &Captures<'_, str>,
    left: (&CompiledFields, usize, usize),
    right: (&CompiledFields, usize, usize),
) -> bool {
    let components = |(fields, base, index): (&CompiledFields, usize, usize)| {
        let parts = fields.date_parts.get_or_init(|| {
            fields
                .field_specs
                .iter()
                .map(|spec| spec.strftime_format.as_deref().and_then(DateParts::new))
                .collect()
        });
        let leader = fields.strftime_leader[index];
        let mut result = BTreeMap::new();
        for (i, part) in parts.iter().enumerate() {
            if i != index && (leader.is_none() || fields.strftime_leader[i] != leader) {
                continue;
            }
            let part = part.as_ref()?;
            let text = fields.capture_at(captures, i, base)?.as_str();
            let groups = part
                .compact
                .as_ref()
                .and_then(|re| re.captures(text))
                .or_else(|| part.regex.captures(text))?;
            for (n, &code) in part.codes.iter().enumerate() {
                let text = groups.get(n + 1)?.as_str();
                let value = match code {
                    'm' | 'd' | 'H' | 'I' | 'M' | 'S' | 'j' | 'V' => text.trim_start_matches('0'),
                    'f' => text.trim_end_matches('0'),
                    _ => text,
                };
                result.insert(code, value);
            }
        }
        Some(result)
    };
    matches!((components(left), components(right)), (Some(a), Some(b)) if a == b)
}

// Only repeated names need scalar normalization (e.g. 01 and 1). Types
// requiring Python, including dates and custom fields, compare as text.
fn scalar_equal(
    left: &FieldSpec,
    a: &str,
    right: &FieldSpec,
    b: &str,
    converters: Option<&Converters>,
    allow_nan: bool,
) -> bool {
    if converters.is_some_and(|m| {
        m.contains_key(converter_key(left)) || m.contains_key(converter_key(right))
    }) {
        return a == b;
    }
    // Unaligned identical tokens need no normalization. Avoid allocating
    // owned copies of ordinary text even when the two captures differ.
    if left.alignment.is_none()
        && right.alignment.is_none()
        && field_specs_match_for_repeat(left, right)
        && ((allow_nan && a == b)
            || matches!(
                left.field_type,
                FieldType::String
                    | FieldType::Letters
                    | FieldType::Word
                    | FieldType::NonLetters
                    | FieldType::NonWhitespace
                    | FieldType::NonDigits
                    | FieldType::BracedContent
            ))
    {
        return a == b;
    }
    match (
        convert_builtin_scalar(left, a),
        convert_builtin_scalar(right, b),
    ) {
        (ConvertOutcome::Ok(x), ConvertOutcome::Ok(y)) => builtin_equal(&x, &y, allow_nan),
        _ => a == b,
    }
}

fn builtin_equal(x: &ConvertedScalar, y: &ConvertedScalar, allow_nan: bool) -> bool {
    use ConvertedScalar::{Decimal, Float, Integer};
    match (x, y) {
        // Nested result equality uses ordinary Python numeric equality,
        // without the signed NaN exception for direct repetitions.
        (Decimal(x), Decimal(y)) => {
            (allow_nan
                || !x
                    .trim()
                    .trim_start_matches(['+', '-'])
                    .eq_ignore_ascii_case("nan"))
                && super::scan::decimal_equal(x, y)
        }
        (Decimal(d), Integer(i)) | (Integer(i), Decimal(d)) => {
            super::scan::decimal_equal(d, &i.to_string())
        }
        (Decimal(d), Float(f)) | (Float(f), Decimal(d)) => {
            // The smallest binary64 quantum is 2^-1074. Fixed-point
            // formatting at that precision preserves every binary digit.
            !f.is_nan() && super::scan::decimal_equal(d, &format!("{f:.1074}"))
        }
        (Float(x), Float(y)) => x == y || (allow_nan && super::matching::same_nan(*x, *y)),
        (Integer(i), Float(f)) | (Float(f), Integer(i)) => {
            f.fract() == 0.0 && *f as i128 == i128::from(*i)
        }
        _ => x == y,
    }
}
