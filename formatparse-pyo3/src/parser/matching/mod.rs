use crate::parser::format_parser::{CompiledFields, FormatParser};
use formatparse_core::{FieldSpec, FieldType};
use pyo3::prelude::*;
use std::collections::HashMap;
use std::sync::Arc;

/// Pattern, field layout, and Python conversion context for [`match_with_captures`].
pub struct CapturedMatchContext<'a> {
    pub pattern: &'a str,
    pub case_sensitive: bool,
    pub fields: &'a Arc<CompiledFields>,
    pub py: Python<'a>,
    pub custom_converters: &'a HashMap<String, Py<PyAny>>,
    pub evaluation: &'a crate::match_rs::Evaluation,
}

/// Captures borrow the input, so even ambiguous alternatives need no Python
/// objects or copies of field values until we select a layout.
pub(crate) enum LayoutMatch<'t> {
    Regex(fancy_regex::Captures<'t, str>),
    /// Known byte range of a single field, or 0..0 for empty default fields.
    Direct(std::ops::Range<usize>),
    /// Known byte ranges for two plain fields.
    DirectPair([std::ops::Range<usize>; 2]),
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
pub(super) use raw::values_equal;

pub(super) fn same_nan(a: f64, b: f64) -> bool {
    a.is_nan() && b.is_nan() && a.is_sign_negative() == b.is_sign_negative()
}

pub(crate) fn builtin_float(spec: &FieldSpec, converters: &HashMap<String, Py<PyAny>>) -> bool {
    matches!(
        spec.field_type,
        FieldType::Float | FieldType::Scientific | FieldType::GeneralNumber
    ) && !converters.contains_key(crate::types::conversion::converter_key(spec))
}

/// Repeated names compare converted values. NaN is unordered, but matching
/// signed NaN tokens should still satisfy a repeated numeric field.
pub(crate) fn repeated_equal(
    py: Python<'_>,
    left: &Py<PyAny>,
    right: &Py<PyAny>,
    allow_nan: bool,
) -> PyResult<bool> {
    use pyo3::types::PyFloat;
    let (a, b) = (left.bind(py), right.bind(py));
    if a.eq(b)? {
        return Ok(true);
    }
    if !allow_nan {
        return Ok(false);
    }
    if let (Ok(x), Ok(y)) = (a.cast_exact::<PyFloat>(), b.cast_exact::<PyFloat>()) {
        return Ok(same_nan(x.value(), y.value()));
    }
    if a.get_type().is(b.get_type())
        && a.get_type().name()? == "Decimal"
        && a.get_type().is(py.import("decimal")?.getattr("Decimal")?)
    {
        return Ok(a.call_method0("is_nan")?.is_truthy()?
            && b.call_method0("is_nan")?.is_truthy()?
            && a.call_method0("is_signed")?
                .eq(b.call_method0("is_signed")?)?);
    }
    Ok(false)
}
