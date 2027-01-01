use super::scan::ScanCursor;
use crate::match_rs::Evaluation;
use crate::parser::format_parser::FormatParser;
use crate::parser::matching::{match_with_captures_raw, CapturedMatchContext};
use crate::unicode_offsets::ByteCharIndexCursor;
use formatparse_core::FieldType;
use pyo3::prelude::*;
use pyo3::types::PyDict;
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
#[pyclass(module = "_formatparse", name = "_FindallIter")]
pub struct FindallIter {
    parser: Arc<FormatParser>,
    haystack: String,
    case_sensitive: bool,
    evaluate_result: bool,
    fast_path: bool,
    extra_types: HashMap<String, Py<PyAny>>,
    max_matches: Option<usize>,
    matches_emitted: usize,
    cursor: ScanCursor,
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
            cursor: ScanCursor::new(&parser.fields, Some(&extra_types))?,
            parser,
            haystack,
            case_sensitive,
            evaluate_result,
            fast_path,
            extra_types,
            max_matches,
            matches_emitted: 0,
            span_cursor: ByteCharIndexCursor::default(),
            ascii_haystack,
        })
    }

    pub(crate) fn into_iterator(mut self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        // The iterator can itself be owned by a converter. Keep the
        // snapshot alongside the scan state, outside the native cursor.
        let converters =
            (!self.extra_types.is_empty()).then(|| std::mem::take(&mut self.extra_types));
        let class = py.import("_formatparse")?.getattr("FindallIter")?;
        Ok(class.call1((Py::new(py, self)?, converters))?.unbind())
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
    fn _next(
        &mut self,
        py: Python<'_>,
        stream: &Bound<'_, PyDict>,
        converters: Option<Py<PyDict>>,
    ) -> PyResult<Option<Py<PyAny>>> {
        if self.at_match_limit() {
            return Ok(None);
        }
        let extra_types = converters.as_ref().map(|map| map.extract(py)).transpose()?;
        let evaluation = if self.evaluate_result {
            Evaluation::Eager(Default::default())
        } else {
            Evaluation::Deferred(converters)
        };
        let regex = self.parser.get_search_regex(self.case_sensitive);
        while let Some(caps) = self.cursor.next(regex, &self.haystack)? {
            if self.fast_path {
                match match_with_captures_raw(&caps, &self.parser.fields, self.case_sensitive) {
                    Ok(Some(mut data)) => {
                        self.cursor.accept();
                        self.matches_emitted += 1;
                        self.normalize_raw_item_spans(&mut data);
                        return Ok(Some(data.to_parse_result(py)?.into_py_any(py)?));
                    }
                    Ok(None) => continue,
                    Err(_) => self.fast_path = false,
                }
            }
            let ctx = CapturedMatchContext {
                pattern: &self.parser.pattern,
                case_sensitive: self.case_sensitive,
                fields: &self.parser.fields,
                py,
                custom_converters: extra_types.as_ref().unwrap_or(&self.extra_types),
                evaluation: &evaluation,
            };
            if let Some(result) = self
                .cursor
                .resolve(caps, regex, &self.haystack, &ctx, Some(stream))
                .map_err(|err| evaluation.annotate(err, &self.haystack, Some(0)))?
            {
                self.cursor.accept();
                self.matches_emitted += 1;
                self.normalize_item_spans(result.bind(py))?;
                return Ok(Some(result));
            }
        }
        Ok(None)
    }
}
