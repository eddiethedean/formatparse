//! Structural matching. Only inspect captures that can rule out a regex hit.

use super::format_parser::Converters;
use super::matching::LayoutMatch;
use super::optional::OptionalFields;
use super::scan::ScanCursor;
use super::FormatParser;
use crate::error::fancy_regex_match_error;
use crate::types::builtin_convert::{convert_builtin_scalar, ConvertOutcome, ConvertedScalar};
use crate::types::conversion::{converter_key, validate_alignment_precision_for_capture};
use fancy_regex::Captures;
use formatparse_core::{FieldSpec, FieldType};
use pyo3::PyResult;

impl FormatParser {
    pub(super) fn needs_capture_checks(&self) -> bool {
        !self.fields.repeated_fields.is_empty()
            || !self.fields.checked_fields.is_empty()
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
        if self.fields.repeated_fields.is_empty() && self.fields.checked_fields.is_empty() {
            return ScanCursor::count_without_captures(regex, string);
        }
        let mut cursor = ScanCursor::new(&self.fields, converters);
        let mut count = 0;
        while let Some(captures) = cursor.next(regex, string)? {
            if self.accepts_structure(&captures, string, false, None, converters)? {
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
                if !child.matches_full(text, true, converters)? {
                    return Ok(false);
                }
            }
        }
        for &(first, next) in &fields.repeated_fields {
            // Date fragments with a shared name form one value.
            if fields.strftime_leader[first].is_some() {
                continue;
            }
            let (Some(a), Some(b)) = (capture(first), capture(next)) else {
                continue;
            };
            let left = &fields.field_specs[first];
            let right = &fields.field_specs[next];
            let custom = converters.is_some_and(|m| m.contains_key(converter_key(left)));
            let equal = if custom {
                a == b
            } else {
                builtin_equal(left, a, right, b)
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

// Only repeated names need scalar normalization (e.g. 01 and 1). Types
// requiring Python, including dates and custom fields, compare as text.
fn builtin_equal(left: &FieldSpec, a: &str, right: &FieldSpec, b: &str) -> bool {
    use ConvertedScalar::{Decimal, Float, Integer};
    // Unaligned identical tokens need no normalization. Avoid allocating
    // owned copies of ordinary text even when the two captures differ.
    if left.alignment.is_none()
        && right.alignment.is_none()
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
