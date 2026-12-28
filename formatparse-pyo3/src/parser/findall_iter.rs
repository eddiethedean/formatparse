use crate::parser::format_parser::FormatParser;
use crate::parser::matching::{match_with_captures, match_with_captures_raw, CapturedMatchContext};
use crate::unicode_offsets::ByteCharIndexCursor;
use formatparse_core::FieldType;
use pyo3::prelude::*;
use pyo3::IntoPyObjectExt;
use std::collections::HashMap;
use std::sync::Arc;

/// Incremental iterator over ``findall``-style matches (issue #13 MVP).
///
/// Yields one match at a time using the same non-overlapping scan as :func:`findall`,
/// without building a full :class:`Results` or list first. This lowers peak memory when
/// you only consume matches sequentially. It does **not** implement arbitrary chunked
/// file I/O or cross-chunk backtracking; use line-by-line reads only when your pattern
/// cannot span physical line breaks.
#[pyclass(module = "_formatparse", name = "FindallIter")]
pub struct FindallIter {
    parser: Arc<FormatParser>,
    haystack: String,
    case_sensitive: bool,
    evaluation: crate::match_rs::Evaluation,
    fast_path: bool,
    extra_types: HashMap<String, Py<PyAny>>,
    max_matches: Option<usize>,
    matches_emitted: usize,
    last_end: usize,
    search_pos: usize,
    span_cursor: ByteCharIndexCursor,
    ascii_haystack: bool,
}

impl FindallIter {
    pub fn new(
        parser: Arc<FormatParser>,
        haystack: String,
        case_sensitive: bool,
        evaluate_result: bool,
        extra_types: HashMap<String, Py<PyAny>>,
        max_matches: Option<usize>,
    ) -> PyResult<Self> {
        let ascii_haystack = haystack.is_ascii();
        let has_custom_converters = !extra_types.is_empty();
        let has_nested_dicts = parser.fields.has_nested_dict_fields.iter().any(|&b| b);
        let has_nested_format_fields = parser
            .fields
            .field_specs
            .iter()
            .any(|s| matches!(s.field_type, FieldType::Nested));
        let fast_path = !has_custom_converters
            && evaluate_result
            && !has_nested_dicts
            && !has_nested_format_fields;
        Ok(Self {
            parser,
            haystack,
            case_sensitive,
            evaluation: crate::match_rs::Evaluation::new(evaluate_result, Some(&extra_types))?,
            fast_path,
            extra_types,
            max_matches,
            matches_emitted: 0,
            last_end: 0,
            search_pos: 0,
            span_cursor: ByteCharIndexCursor::default(),
            ascii_haystack,
        })
    }

    fn at_match_limit(&self) -> bool {
        self.max_matches
            .map(|m| self.matches_emitted >= m)
            .unwrap_or(false)
    }

    fn normalize_item_spans(&mut self, result: &Bound<'_, PyAny>) -> PyResult<()> {
        if !self.ascii_haystack {
            crate::result::normalize_python_result_spans_with_cursor(
                result,
                &self.haystack,
                &mut self.span_cursor,
            )?;
        }
        Ok(())
    }

    fn normalize_raw_item_spans(&mut self, result: &mut crate::parser::raw_match::RawMatchData) {
        if !self.ascii_haystack {
            let Self {
                haystack,
                span_cursor,
                ..
            } = self;
            result.spans_as_char_indices_with_cursor(haystack, span_cursor);
        }
    }
}

#[pymethods]
impl FindallIter {
    fn __iter__(slf: PyRef<'_, Self>) -> PyRef<'_, Self> {
        slf
    }

    fn __next__(mut slf: PyRefMut<'_, Self>, py: Python<'_>) -> PyResult<Option<Py<PyAny>>> {
        if slf.at_match_limit() {
            return Ok(None);
        }
        if slf.fast_path {
            loop {
                if slf.at_match_limit() || slf.search_pos > slf.haystack.len() {
                    return Ok(None);
                }
                let search_regex = slf.parser.get_search_regex(slf.case_sensitive);
                let Some(caps) = search_regex
                    .captures_from_pos(slf.haystack.as_str(), slf.search_pos)
                    .map_err(crate::error::fancy_regex_match_error)?
                else {
                    return Ok(None);
                };
                let Some(m0) = caps.get(0) else {
                    return Err(pyo3::exceptions::PyRuntimeError::new_err(
                        "regex match missing capture group 0",
                    ));
                };
                let match_start = m0.start();
                let match_end = m0.end();

                if match_start < slf.last_end {
                    slf.search_pos = slf.last_end.max(match_start.saturating_add(1));
                    continue;
                }

                match match_with_captures_raw(&caps, &slf.haystack, match_start, &slf.parser.fields)
                {
                    Ok(Some(mut raw_data)) => {
                        slf.last_end = match_end;
                        if match_start == match_end {
                            slf.last_end += 1;
                        }
                        slf.search_pos = slf.last_end;
                        slf.matches_emitted += 1;
                        slf.normalize_raw_item_spans(&mut raw_data);
                        let pr = raw_data.to_parse_result(py)?;
                        return Ok(Some(pr.into_py_any(py)?));
                    }
                    Ok(None) => {
                        slf.search_pos = match_start.saturating_add(1);
                        continue;
                    }
                    Err(_) => {
                        slf.fast_path = false;
                        if slf.last_end == 0 {
                            slf.search_pos = 0;
                        }
                        break;
                    }
                }
            }
        }

        loop {
            if slf.at_match_limit() || slf.search_pos > slf.haystack.len() {
                return Ok(None);
            }
            let search_regex = slf.parser.get_search_regex(slf.case_sensitive);
            let Some(caps) = search_regex
                .captures_from_pos(slf.haystack.as_str(), slf.search_pos)
                .map_err(crate::error::fancy_regex_match_error)?
            else {
                return Ok(None);
            };
            let Some(m0) = caps.get(0) else {
                return Err(pyo3::exceptions::PyRuntimeError::new_err(
                    "regex match missing capture group 0",
                ));
            };
            let match_start = m0.start();
            let match_end = m0.end();

            if match_start < slf.last_end {
                slf.search_pos = slf.last_end.max(match_start.saturating_add(1));
                continue;
            }

            let ctx = CapturedMatchContext {
                pattern: &slf.parser.pattern,
                fields: &slf.parser.fields,
                py,
                custom_converters: &slf.extra_types,
                evaluation: &slf.evaluation,
            };

            match match_with_captures(&caps, &ctx)? {
                Some(result) => {
                    slf.last_end = match_end;
                    if match_start == match_end {
                        slf.last_end += 1;
                    }
                    slf.search_pos = slf.last_end;
                    slf.matches_emitted += 1;
                    slf.normalize_item_spans(result.bind(py))?;
                    return Ok(Some(result));
                }
                None => {
                    slf.search_pos = match_start.saturating_add(1);
                    continue;
                }
            }
        }
    }

    fn __repr__(&self) -> String {
        "<FindallIter>".to_string()
    }
}
