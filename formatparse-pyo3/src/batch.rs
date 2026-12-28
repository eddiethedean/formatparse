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

#[derive(Default)]
pub(crate) struct BatchContext {
    error: Cell<Option<ConversionContext>>,
    active: RefCell<Vec<Py<FormatParser>>>,
}

impl BatchContext {
    /// Composed parsers are mutable Python objects. Guard against cycles when
    /// calling a child directly without going through Python's recursion check.
    pub(crate) fn parse_composed(
        &self,
        parser: &Bound<'_, FormatParser>,
        text: &str,
        evaluation: &Evaluation,
    ) -> PyResult<Option<Py<PyAny>>> {
        if self.active.borrow().iter().any(|p| parser.is(p)) {
            return Err(PyRecursionError::new_err("recursive composed parser"));
        }
        let child = parser.try_borrow()?;
        self.active.borrow_mut().push(parser.clone().unbind());
        let result =
            child.parse_compiled(text, false, child.stored_extra_types.as_ref(), evaluation);
        self.active.borrow_mut().pop();
        result
    }
}

struct ConversionContext {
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
        let Evaluation::Collect(context) = self.evaluation else {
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
        context.error.set(Some(ConversionContext {
            keys: vec![key],
            specifier,
            span,
        }));
    }
}

impl Evaluation {
    pub(crate) fn nested_failure(&self, key: String, offset: usize) {
        if let Self::Collect(context) = self {
            // Nested matching and layout errors have no conversion context.
            if let Some(mut child) = context.error.take() {
                child.keys.push(key);
                child.span = child.span.map(|(a, b)| (offset + a, offset + b));
                context.error.set(Some(child));
            }
        }
    }

    pub(crate) fn batch_error(
        &self,
        py: Python<'_>,
        index: usize,
        input: &str,
        err: PyErr,
    ) -> PyResult<Py<PyAny>> {
        let Self::Collect(context) = self else {
            return Err(err);
        };
        let Some(context) = context.error.take() else {
            return Err(err);
        };
        if !err.is_instance_of::<PyException>(py)
            || err.is_instance_of::<PyMemoryError>(py)
            || err.is_instance_of::<PyRecursionError>(py)
            || err.is_instance_of::<OptionalFieldLimitError>(py)
        {
            return Err(err);
        }

        let mut path = Vec::new();
        for key in context.keys.iter().rev() {
            crate::result::append_capture_path(py, &mut path, key)?;
        }
        let span = context.span.map(|(a, b)| {
            let start = char_len(&input[..a]);
            (start, start + char_len(&input[a..b]))
        });
        Ok(py
            .import("formatparse")?
            .getattr("BatchConversionError")?
            .call1((
                index,
                err.into_value(py),
                PyTuple::new(py, path)?,
                context.specifier,
                span,
            ))?
            .unbind())
    }
}
