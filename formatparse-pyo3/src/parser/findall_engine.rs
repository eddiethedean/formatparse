//! Non-overlapping findall scan (raw fast path and Python fallback).

use super::scan::ScanCursor;
use crate::parser::format_parser::FormatParser;
use crate::parser::matching::{match_with_captures_raw, CapturedMatchContext};
use crate::parser::raw_match::RawMatchData;
use crate::results::Results;
use formatparse_core::FieldType;
use pyo3::prelude::*;
use pyo3::IntoPyObjectExt;
use std::collections::HashMap;
use std::sync::Arc;

/// Find all non-overlapping matches; returns `Results` or a `list` of matches.
pub(crate) fn findall_matches(
    parser: Arc<FormatParser>,
    string: &str,
    extra_types: Option<&HashMap<String, Py<PyAny>>>,
    case_sensitive: bool,
    evaluate_result: bool,
    max_matches: Option<usize>,
) -> PyResult<Py<PyAny>> {
    let at_limit = |count: usize| max_matches.map(|m| count >= m).unwrap_or(false);
    let has_custom_converters = extra_types
        .as_ref()
        .map(|et| !et.is_empty())
        .unwrap_or(false);
    let has_nested_dicts = parser.fields.has_nested_dict_fields.iter().any(|&b| b);
    let has_nested_format_fields = parser
        .fields
        .field_specs
        .iter()
        .any(|s| matches!(s.field_type, FieldType::Nested));

    if !has_custom_converters && evaluate_result && !has_nested_dicts && !has_nested_format_fields {
        let mut raw_results = Vec::new();
        let search_regex = parser.get_search_regex(case_sensitive);
        let mut cursor = ScanCursor::new(&parser.fields, extra_types)?;
        let mut raw_path_failed = false;

        while !at_limit(raw_results.len()) {
            let Some(captures) = cursor.next(search_regex, string)? else {
                break;
            };
            match match_with_captures_raw(&captures, &parser.fields, case_sensitive) {
                Ok(Some(raw_data)) => {
                    cursor.accept();
                    raw_results.push(raw_data);
                }
                Ok(None) => {}
                Err(_) => {
                    raw_path_failed = true;
                    break;
                }
            }
        }

        if !raw_path_failed {
            return Python::attach(|py| -> PyResult<Py<PyAny>> {
                RawMatchData::spans_as_char_indices_all(&mut raw_results, string);
                let results = Results::new(raw_results);
                Py::new(py, results)?.into_py_any(py)
            });
        }
    }

    Python::attach(|py| -> PyResult<Py<PyAny>> {
        let search_regex = parser.get_search_regex(case_sensitive);
        let mut results = Vec::new();
        let mut cursor = ScanCursor::new(&parser.fields, extra_types)?;
        let evaluation = crate::match_rs::Evaluation::new(evaluate_result, extra_types)?;
        let empty = HashMap::new();
        let ctx = CapturedMatchContext {
            pattern: &parser.pattern,
            case_sensitive,
            fields: &parser.fields,
            py,
            custom_converters: extra_types.unwrap_or(&empty),
            evaluation: &evaluation,
        };
        let stream = (!evaluate_result && !parser.fields.repeated_fields.is_empty())
            .then(|| pyo3::types::PyDict::new(py));
        while !at_limit(results.len()) {
            let Some(captures) = cursor.next(search_regex, string)? else {
                break;
            };
            if let Some(result) = cursor
                .resolve(captures, search_regex, string, &ctx, stream.as_ref())
                .map_err(|err| evaluation.annotate(err, string, Some(0)))?
            {
                cursor.accept();
                results.push(result);
            }
        }

        crate::result::normalize_python_results_spans(py, &results, string)?;
        evaluation.result_list(py, results)
    })
}
