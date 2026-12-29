//! Conversion metadata is built only on the error path. The original PyErr
//! still unwinds the selected layout so a failure never triggers a retry.

use crate::match_rs::Evaluation;
use crate::parser::matching::CapturedMatchContext;
use crate::parser::optional::OptionalFieldLimitError;
use crate::parser::FormatParser;
use crate::types::conversion::converter_key;
use crate::unicode_offsets::char_len;
use pyo3::exceptions::{PyException, PyMemoryError, PyRecursionError};
use pyo3::prelude::*;
use pyo3::types::PyTuple;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;

#[derive(Default)]
pub(crate) struct ConversionState {
    error: Cell<Option<Box<CaptureFailure>>>,
    active: RefCell<Vec<Py<FormatParser>>>,
}

impl ConversionState {
    pub(crate) fn record(&self, key: String, specifier: String, span: Option<(usize, usize)>) {
        self.error.set(Some(Box::new(CaptureFailure {
            keys: vec![key],
            specifier,
            span,
        })));
    }

    /// Composed parsers are mutable Python objects. Guard against cycles when
    /// calling a child directly without going through Python's recursion check.
    pub(crate) fn parse_composed(
        &self,
        parser: &Bound<'_, FormatParser>,
        converters: Option<&HashMap<String, Py<PyAny>>>,
        text: &str,
        ctx: &CapturedMatchContext<'_>,
    ) -> PyResult<Option<Py<PyAny>>> {
        if self.active.borrow().iter().any(|p| parser.is(p)) {
            return Err(PyRecursionError::new_err("recursive composed parser"));
        }
        let child = parser.try_borrow()?;
        self.active.borrow_mut().push(parser.clone().unbind());
        let result = child.parse_compiled(text, ctx.case_sensitive, converters, ctx.evaluation);
        self.active.borrow_mut().pop();
        result
    }
}

struct CaptureFailure {
    // Keys use the same convention as FieldSpans, innermost capture first.
    keys: Vec<String>,
    specifier: String,
    span: Option<(usize, usize)>,
}

impl CapturedMatchContext<'_> {
    pub(crate) fn conversion_failed(
        &self,
        i: usize,
        position: usize,
        span: Option<(usize, usize)>,
    ) {
        let Evaluation::Eager(context) = self.evaluation else {
            return;
        };
        let key = self.fields.field_names[i]
            .clone()
            .unwrap_or_else(|| position.to_string());
        let spec = &self.fields.field_specs[i];
        let specifier = if self.fields.strftime_leader[i].is_some() {
            // A split datetime is converted with a single, space-joined format.
            self.fields
                .strftime_leader
                .iter()
                .zip(&self.fields.field_specs)
                .filter(|(leader, _)| **leader == Some(i))
                .filter_map(|(_, part)| part.strftime_format.as_deref())
                .collect::<Vec<_>>()
                .join(" ")
        } else if let Some(fmt) = &spec.strftime_format {
            fmt.clone()
        } else if let Some(ch) = spec.original_type_char {
            ch.to_string()
        } else {
            converter_key(spec).to_owned()
        };
        context.record(key, specifier, span);
    }
}

pub(crate) fn is_conversion_error(py: Python<'_>, err: &PyErr) -> bool {
    err.is_instance_of::<PyException>(py)
        && !err.is_instance_of::<PyMemoryError>(py)
        && !err.is_instance_of::<PyRecursionError>(py)
        && !err.is_instance_of::<OptionalFieldLimitError>(py)
}

/// Raw scan results store character spans and no longer own the input.
pub(crate) fn annotate_decimal(
    py: Python<'_>,
    err: &PyErr,
    key: String,
    span: Option<(usize, usize)>,
) {
    if is_conversion_error(py, err) {
        let failure = CaptureFailure {
            keys: vec![key],
            specifier: "F".to_owned(),
            span,
        };
        let _ = failure.attach(py, err);
    }
}

impl Evaluation {
    pub(crate) fn nested_failure(&self, key: String, offset: usize) {
        if let Self::Eager(context) = self {
            // Nested matching and layout errors have no conversion context.
            if let Some(mut child) = context.error.take() {
                child.keys.push(key);
                child.span = child.span.map(|(a, b)| (offset + a, offset + b));
                context.error.set(Some(child));
            }
        }
    }

    fn take_failure(&self, py: Python<'_>, err: &PyErr) -> Option<Box<CaptureFailure>> {
        let Self::Eager(context) = self else {
            return None;
        };
        let failure = context.error.take()?;
        is_conversion_error(py, err).then_some(failure)
    }

    /// Enrich only the original conversion exception, after nested captures
    /// have unwound. A custom exception must never be replaced by an error
    /// from constructing or assigning its metadata.
    pub(crate) fn annotate(&self, err: PyErr, input: &str, char_offset: Option<usize>) -> PyErr {
        Python::attach(|py| {
            let Some(mut failure) = self.take_failure(py, &err) else {
                return;
            };
            failure.span = failure.char_span(input, char_offset);
            let _ = failure.attach(py, &err);
        });
        err
    }

    pub(crate) fn batch_error(
        &self,
        py: Python<'_>,
        index: usize,
        input: &str,
        err: PyErr,
    ) -> PyResult<Py<PyAny>> {
        let Some(failure) = self.take_failure(py, &err) else {
            return Err(err);
        };
        let span = failure.char_span(input, Some(0));
        Ok(py
            .import("formatparse")?
            .getattr("BatchConversionError")?
            .call1((
                index,
                err.into_value(py),
                failure.path(py)?,
                failure.specifier,
                span,
            ))?
            .unbind())
    }
}

impl CaptureFailure {
    fn path<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyTuple>> {
        let mut path = Vec::new();
        for key in self.keys.iter().rev() {
            crate::result::append_capture_path(py, &mut path, key)?;
        }
        PyTuple::new(py, path)
    }

    fn char_span(&self, input: &str, char_offset: Option<usize>) -> Option<(usize, usize)> {
        let (a, b) = self.span?;
        let start = char_offset? + char_len(input.get(..a)?);
        Some((start, start + char_len(input.get(a..b)?)))
    }

    /// The caller must normalize byte spans to character indices first.
    fn attach(&self, py: Python<'_>, err: &PyErr) -> PyResult<()> {
        let details = py
            .import("formatparse")?
            .getattr("ConversionContext")?
            .call1((self.path(py)?, &self.specifier, self.span))?;
        let value = err.value(py);
        // Like frozen dataclasses, some exceptions restrict __setattr__.
        if value.setattr("formatparse_context", &details).is_err() {
            value
                .getattr("__dict__")?
                .set_item("formatparse_context", details)?;
        }
        Ok(())
    }
}
