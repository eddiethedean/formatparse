//! Raw match data without Python objects (for batch processing).

use crate::field_spans::FieldSpans;
use crate::types::builtin_convert::{convert_builtin_scalar, ConvertOutcome};
use crate::unicode_offsets::{spans_as_char_indices_with_cursor, ByteCharIndexCursor};
use formatparse_core::FieldSpec;
use pyo3::prelude::*;
use pyo3::IntoPyObjectExt;
use std::collections::HashMap;

/// Raw match data without Python objects (for batch processing)
/// This allows us to collect all matches first, then batch convert to Python objects
#[derive(Clone, Debug)]
pub struct RawMatchData {
    pub fixed: Vec<RawValue>,
    pub named: HashMap<String, RawValue>,
    pub span: (usize, usize),
    pub(crate) field_spans: FieldSpans,
}

/// Raw value types (Rust types, not Python objects)
#[derive(Clone, Debug)]
pub enum RawValue {
    String(String),
    Integer(i64),
    BigInteger(String, char),
    Float(f64),
    Decimal(String),
    Boolean(bool),
    None,
}

impl RawMatchData {
    pub fn new() -> Self {
        Self {
            fixed: Vec::new(),
            named: HashMap::new(),
            span: (0, 0),
            field_spans: FieldSpans::default(),
        }
    }

    pub fn with_capacity(field_count: usize) -> Self {
        Self {
            fixed: Vec::with_capacity(field_count),
            named: HashMap::with_capacity(field_count),
            span: (0, 0),
            field_spans: FieldSpans::with_capacity(field_count),
        }
    }

    /// Convert all spans in a findall batch using a single source scan.
    pub fn spans_as_char_indices_all(matches: &mut [Self], haystack: &str) {
        if haystack.is_ascii() || matches.is_empty() {
            return;
        }

        let mut cursor = ByteCharIndexCursor::default();
        for item in matches {
            item.spans_as_char_indices_with_cursor(haystack, &mut cursor);
        }
    }

    pub(crate) fn spans_as_char_indices_with_cursor(
        &mut self,
        haystack: &str,
        cursor: &mut ByteCharIndexCursor,
    ) {
        spans_as_char_indices_with_cursor(haystack, &mut self.span, &mut self.field_spans, cursor);
    }
}

/// Convert a value string to RawValue (no Python objects created)
pub fn convert_value_raw(
    spec: &FieldSpec,
    value: &str,
    case_sensitive: bool,
) -> Result<RawValue, String> {
    match convert_builtin_scalar(spec, value, case_sensitive) {
        ConvertOutcome::Ok(scalar) => Ok(scalar.to_raw_value()),
        ConvertOutcome::NeedsPython => Err(format!(
            "Type {:?} requires Python conversion",
            spec.field_type
        )),
        ConvertOutcome::Err(e) => Err(e),
    }
}

/// Convert RawValue to Py<PyAny> (batch conversion)
impl RawValue {
    pub fn to_py_object(&self, py: Python) -> PyResult<Py<PyAny>> {
        match self {
            RawValue::String(s) => s.into_py_any(py),
            RawValue::Integer(n) => n.into_py_any(py),
            RawValue::BigInteger(s, _) => crate::types::conversion::int_from_text(py, s),
            RawValue::Decimal(s) => crate::types::conversion::decimal_from_text(py, s),
            RawValue::Float(f) => f.into_py_any(py),
            RawValue::Boolean(b) => b.into_py_any(py),
            RawValue::None => Ok(py.None()),
        }
    }
}

/// Convert RawMatchData to ParseResult Python object (optimized batch conversion)
impl RawMatchData {
    fn convert_field(
        &self,
        py: Python<'_>,
        value: &RawValue,
        key: impl ToString,
    ) -> PyResult<Py<PyAny>> {
        value.to_py_object(py).inspect_err(|err| {
            let specifier = match value {
                RawValue::Decimal(_) => 'F',
                RawValue::BigInteger(_, specifier) => *specifier,
                _ => return,
            };
            let key = key.to_string();
            let span = self.field_spans.occurrences(&key).first().copied();
            crate::conversion_context::annotate_raw(py, err, key, specifier, span);
        })
    }

    pub fn to_parse_result(&self, py: Python) -> PyResult<pyo3::Py<crate::result::ParseResult>> {
        use crate::result::ParseResult;

        let fixed: Vec<Py<PyAny>> = self
            .fixed
            .iter()
            .enumerate()
            .map(|(index, v)| self.convert_field(py, v, index))
            .collect::<PyResult<_>>()?;

        let mut named: HashMap<String, Py<PyAny>> = HashMap::with_capacity(self.named.len());
        for (k, v) in &self.named {
            named.insert(k.clone(), self.convert_field(py, v, k)?);
        }

        let parse_result =
            ParseResult::new_with_spans(fixed, named, self.span, self.field_spans.clone());
        Py::new(py, parse_result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use formatparse_core::{FieldSpec, FieldType};

    #[test]
    fn test_raw_match_data_new() {
        let data = RawMatchData::new();
        assert!(data.fixed.is_empty());
        assert!(data.named.is_empty());
        assert_eq!(data.span, (0, 0));
    }

    #[test]
    fn test_convert_value_raw_string() {
        let spec = FieldSpec {
            field_type: FieldType::String,
            ..Default::default()
        };
        let result = convert_value_raw(&spec, "hello", false);
        assert!(matches!(result, Ok(RawValue::String(s)) if s == "hello"));
    }

    #[test]
    fn test_convert_value_raw_integer() {
        let spec = FieldSpec {
            field_type: FieldType::Integer,
            ..Default::default()
        };
        let result = convert_value_raw(&spec, "42", false);
        assert!(matches!(result, Ok(RawValue::Integer(42))));
    }

    #[test]
    fn test_convert_value_raw_invalid_integer() {
        let spec = FieldSpec {
            field_type: FieldType::Integer,
            ..Default::default()
        };
        assert!(convert_value_raw(&spec, "not a number", false).is_err());
    }
}
