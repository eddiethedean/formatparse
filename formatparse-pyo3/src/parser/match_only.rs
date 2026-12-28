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
        if self.matches_empty_defaults(string) {
            return Ok(true);
        }
        let optional = self.optional.as_deref();
        let regex = self.full_regex(case_sensitive);
        let matched = if self.needs_capture_checks() {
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
                LayoutMatch::EmptyDefaultStrings => true,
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
        for &(first, next) in fields.repeated_fields.iter().chain(&fields.aliases) {
            // Date fragments with a shared name form one value.
            if fields.strftime_leader[first].is_some() {
                continue;
            }
            let (Some(a), Some(b)) = (capture(first), capture(next)) else {
                continue;
            };
            let equal = match (&fields.nested_parsers[first], &fields.nested_parsers[next]) {
                (Some(left), Some(right)) => nested_equal(
                    captures,
                    (&left.fields, fields.capture_indices[first]),
                    (&right.fields, fields.capture_indices[next]),
                    converters,
                ),
                (None, None) => scalar_equal(
                    &fields.field_specs[first],
                    a,
                    &fields.field_specs[next],
                    b,
                    converters,
                ),
                _ => false,
            };
            if !equal {
                return Ok(false);
            }
        }
        if let Some(layouts) = optional {
            layouts.check_dictionary_roots(fields, capture)?;
        }
        Ok(true)
    }
}

impl CompiledFields {
    fn value_indices(&self) -> &BTreeMap<FieldKey, usize> {
        self.value_indices.get_or_init(|| {
            let mut position = 0;
            let mut indices = BTreeMap::new();
            for (i, name) in self.field_names.iter().enumerate() {
                let key = match name {
                    Some(name) => FieldKey::Named(super::parse_field_path(name)),
                    None => {
                        let key = FieldKey::Positional(position);
                        position += 1;
                        key
                    }
                };
                indices.insert(key, i);
            }
            indices
        })
    }
}

// Compare the embedded captures directly. Their literal separators, padding
// and source offsets are not part of a child's named or positional values.
fn nested_equal(
    captures: &Captures<'_, str>,
    (left, lbase): (&CompiledFields, usize),
    (right, rbase): (&CompiledFields, usize),
    converters: Option<&Converters>,
) -> bool {
    let equal = |i: usize, j: usize| match (&left.nested_parsers[i], &right.nested_parsers[j]) {
        (Some(a), Some(b)) => nested_equal(
            captures,
            (&a.fields, lbase + left.capture_indices[i]),
            (&b.fields, rbase + right.capture_indices[j]),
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
            ),
            (None, None) => true,
            _ => false,
        },
        _ => false,
    };
    if left.field_names == right.field_names {
        return (0..left.field_count).all(|i| equal(i, i));
    }
    let (a, b) = (left.value_indices(), right.value_indices());
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|((key, &i), (other, &j))| key == other && equal(i, j))
}

// Only repeated names need scalar normalization (e.g. 01 and 1). Types
// requiring Python, including dates and custom fields, compare as text.
fn scalar_equal(
    left: &FieldSpec,
    a: &str,
    right: &FieldSpec,
    b: &str,
    converters: Option<&Converters>,
) -> bool {
    use ConvertedScalar::{Decimal, Float, Integer};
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
        && (a == b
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
        (ConvertOutcome::Ok(x), ConvertOutcome::Ok(y)) => match (&x, &y) {
            (Decimal(x), Decimal(y)) => super::scan::decimal_equal(x, y),
            (Float(x), Float(y)) => x == y || super::matching::same_nan(*x, *y),
            (Integer(i), Float(f)) | (Float(f), Integer(i)) => {
                f.fract() == 0.0 && *f as i128 == i128::from(*i)
            }
            _ => x == y,
        },
        _ => a == b,
    }
}
