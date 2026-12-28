use crate::parser::format_parser::{CompiledFields, FormatParser};
use pyo3::prelude::*;
use std::collections::HashMap;
use std::sync::Arc;

/// Pattern, field layout, and Python conversion context for [`match_with_captures`].
pub struct CapturedMatchContext<'a> {
    pub pattern: &'a str,
    pub fields: &'a Arc<CompiledFields>,
    pub py: Python<'a>,
    pub custom_converters: &'a HashMap<String, Py<PyAny>>,
    pub evaluation: &'a crate::match_rs::Evaluation,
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
    pub fields: &'a Arc<CompiledFields>,
    pub py: Python<'a>,
    pub custom_converters: &'a HashMap<String, Py<PyAny>>,
    pub evaluation: &'a crate::match_rs::Evaluation,
}

pub(super) mod capture;
mod custom_type;
mod nested_dict;
mod py_match;
mod raw;

pub(crate) use custom_type::{field_capture_count, GroupCount};
pub(crate) use nested_dict::insert_bracketed_capture;
pub use py_match::{match_layout, match_with_captures};
pub use raw::match_with_captures_raw;
