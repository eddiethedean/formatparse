use crate::parser::format_parser::FormatParser;
use formatparse_core::{FieldSpec, FieldType};
use pyo3::prelude::*;
use std::collections::HashMap;
use std::sync::Arc;

/// String stored on `Match` when `evaluate_result` is false: fold input continuations for `:ml` / `:blk`.
pub(crate) fn capture_string_for_match_storage(spec: &FieldSpec, raw: &str) -> String {
    if matches!(
        spec.field_type,
        FieldType::Multiline | FieldType::IndentBlock
    ) {
        formatparse_core::normalize_input_line_continuations(raw)
    } else {
        raw.to_string()
    }
}

/// Precomputed field metadata slices passed into capture-based match helpers.
pub struct FieldCaptureSlices<'a> {
    pub field_specs: &'a [FieldSpec],
    pub field_names: &'a [Option<String>],
    pub normalized_names: &'a [Option<String>],
    pub custom_type_groups: &'a [usize],
    pub has_nested_dict_fields: &'a [bool],
    pub nested_parsers: &'a [Option<Arc<FormatParser>>],
}

impl<'a> FieldCaptureSlices<'a> {
    pub fn from_parser(parser: &'a FormatParser) -> Self {
        parser.fields.capture_slices()
    }
}

/// Pattern, field layout, and Python conversion context for [`match_with_captures`].
pub struct CapturedMatchContext<'a> {
    pub pattern: &'a str,
    pub fields: FieldCaptureSlices<'a>,
    pub py: Python<'a>,
    pub custom_converters: &'a HashMap<String, Py<PyAny>>,
    pub evaluate_result: bool,
}

/// Captures borrow the input, so even ambiguous alternatives need no Python
/// objects or copies of field values until we select a layout.
pub(crate) enum LayoutMatch<'t> {
    Regex(fancy_regex::Captures<'t, str>),
    EmptyDefaultStrings,
}

/// Inputs to [`match_layout`] beyond the raw captures.
pub struct RegexMatchContext<'a> {
    pub capture_remainder: bool,
    pub case_sensitive: bool,
    pub optional: Option<&'a super::optional::OptionalFields>,
    pub string: &'a str,
    pub original: &'a FormatParser,
    pub field_specs: &'a [FieldSpec],
    pub field_names: &'a [Option<String>],
    pub normalized_names: &'a [Option<String>],
    pub custom_type_groups: &'a [usize],
    pub nested_parsers: &'a [Option<Arc<FormatParser>>],
    pub py: Python<'a>,
    pub custom_converters: &'a HashMap<String, Py<PyAny>>,
    pub evaluate_result: bool,
}

pub(super) mod capture;
mod custom_type;
mod nested_dict;
mod py_match;
mod raw;

pub use custom_type::validate_custom_type_pattern;
pub use nested_dict::insert_nested_dict;
pub use py_match::{match_layout, match_with_captures};
pub use raw::match_with_captures_raw;
