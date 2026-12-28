use crate::error;
use crate::parser::format_parser::CompiledFields;
use crate::parser::matching::insert_bracketed_capture;
use crate::result::{ChildCaptures, ParseResult};
use crate::unicode_offsets::{
    spans_as_char_indices, spans_as_char_indices_with_cursor, ByteCharIndexCursor,
};
use pyo3::prelude::*;
use pyo3::IntoPyObjectExt;
use std::collections::HashMap;
use std::sync::Arc;

/// A repeated field can compare unequal only after applying its converter.
/// Keep one input for bounded replay instead of a capture copy per layout.
struct DeferredLayouts {
    input: String,
    case_sensitive: bool,
    parser: crate::parser::FormatParser,
}

/// Owned components for constructing a [`Match`].
pub struct MatchInit {
    pub pattern: String,
    pub(crate) fields: Arc<CompiledFields>,
    pub captures: Vec<Option<String>>,
    pub span: (usize, usize),
    pub field_spans: HashMap<String, (usize, usize)>,
}

/// Match object that stores raw regex captures without type conversion
#[pyclass(skip_from_py_object)]
#[derive(Clone, Default)]
pub struct Match {
    deferred_layouts: Option<Arc<DeferredLayouts>>,
    #[pyo3(get)]
    pattern: String,
    fields: Arc<CompiledFields>,
    // Converter callables belong to the caller, even when the regex is cached.
    converters: Option<Arc<HashMap<String, Py<PyAny>>>>,
    captures: Vec<Option<String>>, // Raw captured strings
    #[pyo3(get)]
    pub span: (usize, usize),
    pub(crate) field_spans: HashMap<String, (usize, usize)>, // Spans by original field name
}

#[pymethods]
impl Match {
    /// Evaluate the match to convert captured values to their types
    #[pyo3(signature = (*, extra_types=None))]
    fn evaluate_result(
        &self,
        py: Python,
        extra_types: Option<HashMap<String, Py<PyAny>>>,
    ) -> PyResult<Py<PyAny>> {
        if let Some(deferred) = &self.deferred_layouts {
            let converters = crate::parser::format_parser_pymethods::merge_call_extra_types(
                py,
                &deferred.parser.stored_extra_types,
                extra_types,
            )?;
            let result = deferred.parser.parse_internal(
                &deferred.input,
                deferred.case_sensitive,
                converters.as_ref(),
                true,
            )?;
            let result =
                crate::result::normalize_optional_python_result_spans(result, &deferred.input)?;
            return Ok(result.unwrap_or_else(|| py.None()));
        }
        // Borrow the saved mapping for ordinary evaluation. Per-call overrides
        // replace individual converters without changing subsequent evaluations.
        let mut overrides = extra_types.unwrap_or_default();
        let converters = match self.converters.as_deref() {
            Some(stored) if overrides.is_empty() => stored,
            Some(stored) => {
                for (key, value) in stored {
                    overrides
                        .entry(key.clone())
                        .or_insert_with(|| value.clone_ref(py));
                }
                &overrides
            }
            None => &overrides,
        };
        let mut children = ChildCaptures::new();
        let mut fixed = Vec::new();
        let mut named: HashMap<String, Py<PyAny>> = HashMap::new();

        // Apply type conversions using stored field specs
        for (i, spec) in self.fields.field_specs.iter().enumerate() {
            if let Some(value_str) = self.captures[i].as_deref() {
                if !crate::types::conversion::validate_alignment_precision_for_capture(
                    spec, value_str,
                ) {
                    return Err(pyo3::exceptions::PyValueError::new_err(
                        "capture failed alignment/precision validation",
                    ));
                }
                let converted = match self.fields.strftime_leader[i] {
                    Some(leader) if leader != i => continue,
                    Some(leader) => self
                        .fields
                        .merged_datetime(py, leader, |j| self.captures[j].as_deref())?,
                    None => self.fields.convert_capture(
                        py,
                        i,
                        fixed.len(),
                        value_str,
                        converters,
                        &mut children,
                    )?,
                };
                let Some(converted) = converted else {
                    return Ok(py.None());
                };

                if let Some(original_name) = self.fields.field_names.get(i).and_then(|n| n.as_ref())
                {
                    if self.fields.has_nested_dict_fields[i] {
                        if !insert_bracketed_capture(&mut named, original_name, converted, py)? {
                            return Ok(py.None());
                        }
                    } else {
                        // Regular flat field name
                        // Check for repeated field names - values must match
                        if let Some(existing_value) = named.get(original_name.as_str()) {
                            let existing_obj = existing_value.clone_ref(py);
                            let converted_obj = converted.clone_ref(py);
                            let are_equal: bool =
                                existing_obj.bind(py).eq(converted_obj.bind(py))?;
                            if !are_equal {
                                return Err(error::repeated_name_error(original_name));
                            }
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
    pub(crate) fn deferred_layouts(ctx: &crate::parser::matching::RegexMatchContext<'_>) -> Self {
        // The cache shares compiled parsers between equivalent converter
        // patterns. Keep this caller's actual functions alongside the regex.
        let mut parser = ctx.original.clone();
        parser.stored_extra_types = Some(
            ctx.custom_converters
                .iter()
                .map(|(key, value)| (key.clone(), value.clone_ref(ctx.py)))
                .collect(),
        );
        Self {
            pattern: ctx.original.pattern.clone(),
            span: (0, ctx.string.len()),
            deferred_layouts: Some(Arc::new(DeferredLayouts {
                input: ctx.string.to_owned(),
                case_sensitive: ctx.case_sensitive,
                parser,
            })),
            ..Self::default()
        }
    }

    pub(crate) fn new(
        init: MatchInit,
        py: Python<'_>,
        converters: &HashMap<String, Py<PyAny>>,
    ) -> Self {
        Self {
            converters: (!converters.is_empty()).then(|| {
                Arc::new(
                    converters
                        .iter()
                        .map(|(key, value)| (key.clone(), value.clone_ref(py)))
                        .collect(),
                )
            }),
            deferred_layouts: None,
            pattern: init.pattern,
            fields: init.fields,
            captures: init.captures,
            span: init.span,
            field_spans: init.field_spans,
        }
    }

    pub fn with_offset(mut self, offset: usize) -> Self {
        self.span = (self.span.0 + offset, self.span.1 + offset);
        self.field_spans = self
            .field_spans
            .into_iter()
            .map(|(k, (start, end))| (k, (start + offset, end + offset)))
            .collect();
        self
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
