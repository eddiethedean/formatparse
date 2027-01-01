use crate::error;
use crate::field_spans::FieldSpans;
use crate::parser::format_parser::CompiledFields;
use crate::parser::matching::{builtin_float, insert_bracketed_capture};
use crate::result::{ChildCaptures, ParseResult};
use crate::unicode_offsets::{
    spans_as_char_indices, spans_as_char_indices_with_cursor, ByteCharIndexCursor,
};
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyList};
use pyo3::IntoPyObjectExt;
use std::collections::HashMap;
use std::sync::Arc;

pub(crate) enum Evaluation {
    Eager(crate::conversion_context::ConversionState),
    Deferred(Option<Py<PyDict>>),
}

impl Evaluation {
    pub(crate) fn new(
        evaluate: bool,
        converters: Option<&HashMap<String, Py<PyAny>>>,
    ) -> PyResult<Self> {
        if evaluate {
            return Ok(Self::Eager(Default::default()));
        }
        let Some(map) = converters.filter(|m| !m.is_empty()) else {
            return Ok(Self::Deferred(None));
        };
        Python::attach(|py| {
            let saved = PyDict::new(py);
            for (key, value) in map {
                saved.set_item(key, value)?;
            }
            Ok(Self::Deferred(Some(saved.unbind())))
        })
    }

    pub(crate) fn result_list(&self, py: Python<'_>, items: Vec<Py<PyAny>>) -> PyResult<Py<PyAny>> {
        if matches!(self, Self::Deferred(_)) {
            // A list populated via PyList_SetItem can keep its elements in
            // opaque C storage on PyPy. Append so the GC sees the entire cycle.
            let list = PyList::empty(py);
            for item in items {
                list.append(item)?;
            }
            return Ok(list.into());
        }
        Ok(PyList::new(py, items)?.into())
    }

    // PyPy does not reliably traverse Rust-owned references. Store the shared
    // snapshot on the Python wrapper and keep the raw captures converter-free.
    pub(crate) fn wrap(&self, py: Python<'_>, raw: Match) -> PyResult<Py<PyAny>> {
        self.wrap_scan(py, raw, None)
    }

    pub(crate) fn wrap_scan(
        &self,
        py: Python<'_>,
        raw: Match,
        state: Option<(&Py<PyDict>, usize)>,
    ) -> PyResult<Py<PyAny>> {
        let Self::Deferred(saved) = self else {
            unreachable!()
        };
        let class = py.import("_formatparse")?.getattr("Match")?;
        Ok(class
            .call1((Py::new(py, raw)?, saved.as_ref(), state))?
            .unbind())
    }
}

/// A repeated field can compare unequal only after applying its converter.
/// Keep one input for bounded replay instead of a capture copy per layout.
struct DeferredLayouts {
    input: String,
    parser: crate::parser::FormatParser,
}

/// Owned components for constructing a [`Match`].
pub struct MatchInit {
    pub pattern: String,
    pub case_sensitive: bool,
    pub(crate) fields: Arc<CompiledFields>,
    pub captures: Vec<Option<String>>,
    pub span: (usize, usize),
    pub(crate) field_spans: FieldSpans,
}

/// Match object that stores raw regex captures without type conversion
#[pyclass(skip_from_py_object)]
#[derive(Default)]
pub struct Match {
    deferred_layouts: Option<Box<DeferredLayouts>>,
    deferred_scan: Option<Box<crate::parser::scan::DeferredScan>>,
    #[pyo3(get)]
    pattern: String,
    case_sensitive: bool,
    fields: Arc<CompiledFields>,
    captures: Vec<Option<String>>, // Raw captured strings
    pub span: (usize, usize),
    pub(crate) field_spans: FieldSpans, // Spans by original field name
}

#[pymethods]
impl Match {
    #[getter]
    fn span(&self) -> (usize, usize) {
        self.deferred_scan
            .as_ref()
            .map_or(self.span, |scan| scan.provisional_span(self.span))
    }

    /// Evaluate the match to convert captured values to their types
    #[pyo3(signature = (*, extra_types=None, _state=None))]
    fn evaluate_result(
        &self,
        py: Python,
        extra_types: Option<HashMap<String, Py<PyAny>>>,
        _state: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<Py<PyAny>> {
        let converters = &extra_types.unwrap_or_default();
        let ctx = crate::parser::matching::CapturedMatchContext {
            pattern: &self.pattern,
            case_sensitive: self.case_sensitive,
            fields: &self.fields,
            py,
            custom_converters: converters,
            evaluation: &Evaluation::Eager(Default::default()),
        };
        if let Some(scan) = &self.deferred_scan {
            return scan.evaluate(&ctx, self.span.0, _state);
        }
        if let Some(deferred) = &self.deferred_layouts {
            let result = deferred.parser.parse_internal(
                &deferred.input,
                self.case_sensitive,
                Some(converters),
                true,
            )?;
            let result =
                crate::result::normalize_optional_python_result_spans(result, &deferred.input)?;
            return Ok(result.unwrap_or_else(|| py.None()));
        }
        let mut children = ChildCaptures::new();
        let mut fixed = Vec::new();
        let mut named: HashMap<String, Py<PyAny>> = HashMap::new();

        // Apply type conversions using stored field specs
        for (i, spec) in self.fields.field_specs.iter().enumerate() {
            if let Some(value_str) = self.captures[i].as_deref() {
                if !crate::types::conversion::validate_alignment_precision_for_capture(
                    spec,
                    value_str,
                    self.case_sensitive,
                ) {
                    return Err(pyo3::exceptions::PyValueError::new_err(
                        "capture failed alignment/precision validation",
                    ));
                }
                let converted = match self.fields.strftime_leader[i] {
                    Some(leader) if leader != i => continue,
                    Some(leader) => self
                        .fields
                        .merged_datetime(
                            py,
                            leader,
                            |j| self.captures[j].as_deref(),
                            self.case_sensitive,
                        )
                        .inspect_err(|_| ctx.conversion_failed(i, fixed.len(), None)),
                    None => ctx.convert_capture(i, fixed.len(), value_str, 0, &mut children),
                }
                .map_err(|err| {
                    // Saved spans are already absolute character indices. The
                    // conversion itself saw only this capture's original text.
                    ctx.evaluation
                        .annotate(err, value_str, self.capture_start(i, fixed.len()))
                })?;
                let Some(converted) = converted else {
                    return Ok(py.None());
                };

                if let Some(original_name) = self.fields.field_names.get(i).and_then(|n| n.as_ref())
                {
                    if self.fields.has_nested_dict_fields[i] {
                        if !insert_bracketed_capture(
                            &mut named,
                            original_name,
                            converted,
                            py,
                            builtin_float(spec, converters),
                        )? {
                            return Ok(py.None());
                        }
                    } else {
                        // Regular flat field name
                        // Check for repeated field names - values must match
                        if let Some(existing_value) = named.get(original_name.as_str()) {
                            let builtin = builtin_float(spec, converters);
                            if !ParseResult::capture_values_equal(
                                py,
                                existing_value,
                                &converted,
                                builtin,
                            )? {
                                // Exact decimals can differ beyond binary float
                                // precision. Preserve the established mismatch
                                // exception for other fields and user converters.
                                if builtin && spec.original_type_char == Some('F') {
                                    return Ok(py.None());
                                }
                                return Err(error::repeated_name_error(original_name));
                            }
                            // Retain the first representation, as eager evaluation does.
                            continue;
                        }
                        named.insert(original_name.clone(), converted);
                    }
                } else {
                    fixed.push(converted);
                }
            }
        }

        let parse_result =
            ParseResult::new_with_spans(fixed, named, self.span, self.field_spans.clone())
                .with_children(children);
        // Py::new() is already optimized when GIL is held
        Py::new(py, parse_result)?.into_py_any(py)
    }
}

impl Match {
    fn capture_start(&self, i: usize, position: usize) -> Option<usize> {
        let Some(name) = &self.fields.field_names[i] else {
            return self
                .field_spans
                .occurrences(&position.to_string())
                .first()
                .map(|s| s.0);
        };
        // A repeated name can fail on any occurrence. Count only captures
        // present in this layout, and only on the failure path.
        let occurrence = self.fields.field_names[..i]
            .iter()
            .zip(&self.captures)
            .filter(|(key, text)| key.as_ref() == Some(name) && text.is_some())
            .count();
        self.field_spans
            .occurrences(name)
            .get(occurrence)
            .map(|s| s.0)
    }

    pub(crate) fn deferred_scan(
        ctx: &crate::parser::matching::CapturedMatchContext<'_>,
        span: (usize, usize),
        scan: crate::parser::scan::DeferredScan,
    ) -> Self {
        Self {
            pattern: ctx.pattern.to_owned(),
            case_sensitive: ctx.case_sensitive,
            fields: ctx.fields.clone(),
            span,
            deferred_scan: Some(Box::new(scan)),
            ..Self::default()
        }
    }

    pub(crate) fn deferred_layouts(ctx: &crate::parser::matching::RegexMatchContext<'_>) -> Self {
        // The cache shares compiled parsers between equivalent converter
        // patterns. Keep this caller's actual functions alongside the regex.
        let mut parser = ctx.original.clone();
        parser.stored_extra_types = None;
        Self {
            pattern: ctx.original.pattern.clone(),
            case_sensitive: ctx.case_sensitive,
            span: (0, ctx.string.len()),
            deferred_layouts: Some(Box::new(DeferredLayouts {
                input: ctx.string.to_owned(),
                parser,
            })),
            ..Self::default()
        }
    }

    pub(crate) fn new(init: MatchInit) -> Self {
        Self {
            deferred_layouts: None,
            deferred_scan: None,
            pattern: init.pattern,
            case_sensitive: init.case_sensitive,
            fields: init.fields,
            captures: init.captures,
            span: init.span,
            field_spans: init.field_spans,
        }
    }

    pub fn add_offset(&mut self, offset: usize) {
        self.span = (self.span.0 + offset, self.span.1 + offset);
        self.field_spans.add_offset(offset);
    }

    pub fn spans_as_char_indices(&mut self, haystack: &str) {
        spans_as_char_indices(haystack, &mut self.span, &mut self.field_spans);
    }

    pub(crate) fn spans_as_char_indices_with_cursor(
        &mut self,
        haystack: &str,
        cursor: &mut ByteCharIndexCursor,
    ) {
        spans_as_char_indices_with_cursor(haystack, &mut self.span, &mut self.field_spans, cursor);
    }
}
