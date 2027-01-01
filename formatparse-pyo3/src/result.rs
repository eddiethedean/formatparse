use crate::field_spans::{FieldSpans, Occurrence};
use crate::unicode_offsets::{
    spans_as_char_indices, spans_as_char_indices_with_cursor, ByteCharIndexCursor,
};
use pyo3::class::{PyTraverseError, PyVisit};
use pyo3::exceptions::{PyIndexError, PyTypeError};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyDict, PyInt, PyList, PySlice, PyString, PyTuple, PyType};
use pyo3::types::{PyWeakrefMethods, PyWeakrefReference};
use pyo3::IntoPyObjectExt;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

pub(crate) type ChildCaptures = HashMap<String, Py<ParseResult>>;

/// Extend a Python capture path using the key convention shared by FieldSpans
/// and batch conversion failures.
pub(crate) fn append_capture_path(
    py: Python<'_>,
    path: &mut Vec<Py<PyAny>>,
    key: &str,
) -> PyResult<()> {
    if let Ok(index) = key.parse::<usize>() {
        path.push(index.into_py_any(py)?);
    } else {
        for segment in crate::parser::parse_field_path(key) {
            path.push(segment.into_py_any(py)?);
        }
    }
    Ok(())
}

pub(crate) fn positional_index(key: &Bound<'_, PyAny>) -> PyResult<Option<isize>> {
    if key.is_exact_instance_of::<PyString>() {
        return Ok(None);
    }
    // Resolve __index__ once before narrowing its result. An OverflowError
    // raised inside __index__ must not be mistaken for an oversized result.
    let py = key.py();
    let index = if key.is_instance_of::<PyInt>() {
        key.extract::<isize>()
    } else {
        match py.import("operator")?.call_method1("index", (key,)) {
            Ok(index) => index.extract::<isize>(),
            Err(err) if err.is_instance_of::<PyTypeError>(py) => return Ok(None),
            Err(err) => return Err(err),
        }
    };
    index
        .map(Some)
        .map_err(|_| PyIndexError::new_err("Index out of range"))
}

#[pyclass(from_py_object, subclass)]
pub struct ParseResult {
    #[pyo3(get)]
    pattern_name: Option<Py<PyString>>,
    fixed: Vec<Py<PyAny>>,
    named: HashMap<String, Py<PyAny>>,
    python_values: Option<Py<PyWeakrefReference>>,
    pub span: (usize, usize),
    pub(crate) field_spans: FieldSpans, // Maps field index/name to (start, end)
    // Each result must own exactly the references reported to the cyclic GC.
    children: Option<Box<ChildCaptures>>,
}

impl Clone for ParseResult {
    fn clone(&self) -> Self {
        Python::attach(|py| Self {
            python_values: self.python_values.as_ref().map(|r| r.clone_ref(py)),
            pattern_name: self.pattern_name.as_ref().map(|name| name.clone_ref(py)),
            fixed: self.fixed.iter().map(|obj| obj.clone_ref(py)).collect(),
            named: self
                .named
                .iter()
                .map(|(k, v)| (k.clone(), v.clone_ref(py)))
                .collect(),
            span: self.span,
            field_spans: self.field_spans.clone(),
            children: self.children.as_ref().map(|children| {
                Box::new(
                    children
                        .iter()
                        .map(|(k, v)| (k.clone(), v.clone_ref(py)))
                        .collect(),
                )
            }),
        })
    }
}

/// Truncate by Unicode scalar values so we never split inside a codepoint.
fn repr_trunc(s: &str, max_chars: usize) -> String {
    if max_chars < 3 {
        return "...".to_string();
    }
    let n = s.chars().count();
    if n <= max_chars {
        return s.to_string();
    }
    let take = max_chars.saturating_sub(3);
    s.chars().take(take).collect::<String>() + "..."
}

impl ParseResult {
    pub(crate) fn with_pattern_name<'py>(
        result: Bound<'py, Self>,
        name: Bound<'py, PyString>,
    ) -> PyResult<Py<Self>> {
        if name.is_exact_instance_of::<PyString>() {
            result.borrow_mut().pattern_name = Some(name.unbind());
            return Ok(result.unbind());
        }
        // PyPy cannot trace a native reference back to a key that caches this
        // result. Move the captures and spans into a subclass with a Python slot.
        static NAMED: PyOnceLock<Py<PyType>> = PyOnceLock::new();
        let class = NAMED.import(result.py(), "_formatparse", "_NamedParseResult")?;
        let named = class.call1((name,))?.cast_into::<Self>()?;
        std::mem::swap(&mut *result.borrow_mut(), &mut *named.try_borrow_mut()?);
        Ok(named.unbind())
    }

    // PyPy ignores tp_traverse for native objects. Buffered results there
    // keep their references on the Python instance. Read a snapshot without
    // removing those references, since converters may share the same result.
    fn values(&self, py: Python<'_>) -> PyResult<Cow<'_, Self>> {
        let Some(reference) = &self.python_values else {
            return Ok(Cow::Borrowed(self));
        };
        let values = reference
            .bind(py)
            .upgrade()
            .ok_or_else(|| pyo3::exceptions::PyRuntimeError::new_err("missing result values"))?;
        let mut view = self.clone();
        view.python_values = None;
        view.fixed = values.get_item("fixed")?.extract()?;
        view.named = values.get_item("named")?.extract()?;
        view.children = values
            .get_item("children")?
            .extract::<Option<ChildCaptures>>()?
            .map(Box::new);
        Ok(Cow::Owned(view))
    }

    /// Move every reachable result's references to its own Python instance
    /// on PyPy, including user results which are not in the parser's child map.
    pub(crate) fn share_values(
        result: &Bound<'_, Self>,
        storage: &Bound<'_, PyType>,
    ) -> PyResult<()> {
        let py = result.py();
        let mut pending = vec![result.clone().into_any()];
        let mut seen = HashSet::new();
        while let Some(item) = pending.pop() {
            if !seen.insert(item.as_ptr()) {
                continue;
            }
            if let Ok(result) = item.cast::<Self>() {
                let mut data = result.try_borrow_mut()?;
                if data.python_values.is_some() {
                    continue;
                }
                let values = storage.call0()?.cast_into::<PyDict>()?;
                let reference = PyWeakrefReference::new(&values)?;
                let fixed = PyList::empty(py);
                for value in &data.fixed {
                    fixed.append(value)?;
                }
                values.set_item("fixed", fixed)?;
                values.set_item("named", &data.named)?;
                values.set_item("children", data.children.as_deref())?;
                result
                    .getattr("__dict__")?
                    .set_item("_formatparse_batch_values", &values)?;
                data.python_values = Some(reference.unbind());
                pending.extend(data.fixed.drain(..).map(|v| v.into_bound(py)));
                pending.extend(data.named.drain().map(|(_, v)| v.into_bound(py)));
                if let Some(children) = data.children.take() {
                    pending.extend(children.into_values().map(|v| v.into_bound(py).into_any()));
                }
            } else if let Ok(dict) = item.cast_exact::<PyDict>() {
                pending.extend(dict.values().iter());
            } else if let Ok(list) = item.cast_exact::<PyList>() {
                pending.extend(list.iter());
            } else if let Ok(tuple) = item.cast_exact::<PyTuple>() {
                pending.extend(tuple.iter());
            }
        }
        Ok(())
    }

    // A deferred scan may need to save a result until an earlier match
    // is requested. Keep converter outputs in Python containers during
    // that interval so the GC can see cycles through the owning match.
    pub(crate) fn park_values(&mut self, window: &Bound<'_, PyDict>) -> PyResult<()> {
        let fixed = PyList::empty(window.py());
        for value in self.fixed.drain(..) {
            fixed.append(value)?;
        }
        window.set_item("fixed", fixed)?;
        window.set_item("named", std::mem::take(&mut self.named))?;
        // A child is itself a native result. Moving the parent mapping alone
        // would leave the child's converter outputs invisible to Python.
        if let Some(children) = &self.children {
            let saved = PyDict::new(window.py());
            for (key, child) in children.iter() {
                let values = PyDict::new(window.py());
                child.borrow_mut(window.py()).park_values(&values)?;
                saved.set_item(key, values)?;
            }
            window.set_item("children", saved)?;
        }
        Ok(())
    }

    pub(crate) fn restore_values(&mut self, window: &Bound<'_, PyDict>) -> PyResult<()> {
        self.fixed = window.call_method1("pop", ("fixed",))?.extract()?;
        self.named = window.call_method1("pop", ("named",))?.extract()?;
        if let Some(children) = &self.children {
            let saved = window.call_method1("pop", ("children",))?;
            for (key, child) in children.iter() {
                let values = saved.get_item(key)?;
                child
                    .borrow_mut(window.py())
                    .restore_values(values.cast::<PyDict>()?)?;
            }
        }
        Ok(())
    }

    pub fn new(
        fixed: Vec<Py<PyAny>>,
        named: HashMap<String, Py<PyAny>>,
        span: (usize, usize),
    ) -> Self {
        Self {
            pattern_name: None,
            python_values: None,
            fixed,
            named,
            span,
            field_spans: FieldSpans::default(),
            children: None,
        }
    }

    pub(crate) fn new_with_spans(
        fixed: Vec<Py<PyAny>>,
        named: HashMap<String, Py<PyAny>>,
        span: (usize, usize),
        field_spans: FieldSpans,
    ) -> Self {
        Self {
            pattern_name: None,
            python_values: None,
            fixed,
            named,
            span,
            field_spans,
            children: None,
        }
    }

    pub(crate) fn with_children(mut self, children: ChildCaptures) -> Self {
        if !children.is_empty() {
            self.children = Some(Box::new(children));
        }
        self
    }

    /// Repeated captures can produce separate child results with equal values
    /// but different spellings and spans. Compare only the converted contents.
    pub(crate) fn capture_values_equal(
        py: Python<'_>,
        left: &Py<PyAny>,
        right: &Py<PyAny>,
        allow_nan: bool,
    ) -> PyResult<bool> {
        let (left, right) = (left.bind(py), right.bind(py));
        if !left.is_instance_of::<Self>() || !right.is_instance_of::<Self>() {
            return crate::parser::matching::repeated_equal(
                py,
                left.as_unbound(),
                right.as_unbound(),
                allow_nan,
            );
        }
        // Child results can appear below bracket dictionaries. Walk these
        // containers iteratively, including any shared or cyclic custom values.
        let mut pending = vec![(left.clone(), right.clone())];
        let mut seen = HashSet::new();
        while let Some((x, y)) = pending.pop() {
            if let (Ok(a), Ok(b)) = (x.cast::<Self>(), y.cast::<Self>()) {
                if !seen.insert((x.as_ptr(), y.as_ptr())) {
                    continue;
                }
                let (a, b) = (a.borrow(), b.borrow());
                let (a, b) = (a.values(py)?, b.values(py)?);
                if a.fixed.len() != b.fixed.len() || a.named.len() != b.named.len() {
                    return Ok(false);
                }
                for (v, w) in a.fixed.iter().zip(&b.fixed) {
                    pending.push((v.bind(py).clone(), w.bind(py).clone()));
                }
                for (name, v) in &a.named {
                    let Some(w) = b.named.get(name) else {
                        return Ok(false);
                    };
                    pending.push((v.bind(py).clone(), w.bind(py).clone()));
                }
            } else if let (Ok(a), Ok(b)) = (x.cast_exact::<PyDict>(), y.cast_exact::<PyDict>()) {
                if !seen.insert((x.as_ptr(), y.as_ptr())) {
                    continue;
                }
                if a.len() != b.len() {
                    return Ok(false);
                }
                for (key, v) in a.iter() {
                    let Some(w) = b.get_item(key)? else {
                        return Ok(false);
                    };
                    pending.push((v, w));
                }
            } else if !x.eq(&y)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// All spans have already been normalized to Python character indices.
    fn collect_path_spans(
        &self,
        output: &Bound<'_, PyDict>,
        path: &mut Vec<Py<PyAny>>,
        offset: usize,
    ) -> PyResult<()> {
        let py = output.py();
        let view = self.values(py)?;
        // A merged datetime may start before an alias but finish after it.
        // Visit spans in order of their final fragment so the last capture wins.
        let mut spans: Vec<_> = self.field_spans.primary(Occurrence::Last).collect();
        spans.sort_unstable_by_key(|&(key, (start, end))| (end, start, key));
        for (key, (start, end)) in spans {
            let depth = path.len();
            append_capture_path(py, path, key)?;
            output.set_item(
                PyTuple::new(py, path.iter())?,
                (offset + start, offset + end),
            )?;
            if let Some(child) = view
                .children
                .as_ref()
                .and_then(|children| children.get(key))
            {
                child
                    .borrow(py)
                    .collect_path_spans(output, path, offset + start)?;
            }
            path.truncate(depth);
        }
        Ok(())
    }

    pub fn with_offset(mut self, offset: usize) -> Self {
        self.span = (self.span.0 + offset, self.span.1 + offset);
        self.field_spans.add_offset(offset);
        self
    }

    /// Convert absolute byte spans in `haystack` to Python character indices.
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

    fn fixed_at(&self, index: isize) -> Option<&Py<PyAny>> {
        let position = if index < 0 {
            self.fixed.len().checked_add_signed(index)?
        } else {
            index as usize
        };
        self.fixed.get(position)
    }

    /// Rich but bounded string for `__repr__` / `__str__` (sorted `named` keys for stability).
    fn format_display(&self, py: Python<'_>) -> PyResult<String> {
        const MAX_KEYS: usize = 12;
        const MAX_VAL_CHARS: usize = 120;
        const MAX_FIXED: usize = 8;

        let mut keys: Vec<_> = self.named.keys().cloned().collect();
        keys.sort();

        let mut named_parts = Vec::new();
        for k in keys.iter().take(MAX_KEYS) {
            let Some(v) = self.named.get(k) else {
                continue;
            };
            // Use Python `repr(key)` so dict-style output matches CPython (single-quoted keys),
            // not Rust `Debug` / `{:?}` which uses double quotes.
            let key_repr: String = PyString::new(py, k.as_str()).repr()?.extract()?;
            let r: String = v.bind(py).repr()?.extract()?;
            named_parts.push(format!("{}: {}", key_repr, repr_trunc(&r, MAX_VAL_CHARS)));
        }
        let mut named_body = named_parts.join(", ");
        if keys.len() > MAX_KEYS {
            named_body.push_str(&format!(", ... (+{} more)", keys.len() - MAX_KEYS));
        }
        let named_display = format!("{{{}}}", named_body);

        let fixed_display = if self.fixed.is_empty() {
            "()".to_string()
        } else {
            let mut fp = Vec::new();
            for obj in self.fixed.iter().take(MAX_FIXED) {
                let r: String = obj.bind(py).repr()?.extract()?;
                fp.push(repr_trunc(&r, MAX_VAL_CHARS));
            }
            if self.fixed.len() > MAX_FIXED {
                format!(
                    "({}, ... (+{} more))",
                    fp.join(", "),
                    self.fixed.len() - MAX_FIXED
                )
            } else {
                format!("({})", fp.join(", "))
            }
        };

        Ok(format!(
            "<ParseResult span={:?} named={} fixed={}>",
            self.span, named_display, fixed_display
        ))
    }
}

/// Convert the span data in one result at the Python API boundary.
pub(crate) fn normalize_python_result_spans(
    result: &Bound<'_, PyAny>,
    haystack: &str,
) -> PyResult<()> {
    if haystack.is_ascii() {
        return Ok(());
    }
    let mut cursor = ByteCharIndexCursor::default();
    normalize_python_result_spans_with_cursor(result, haystack, &mut cursor)
}

pub(crate) fn normalize_python_result_spans_with_cursor(
    result: &Bound<'_, PyAny>,
    haystack: &str,
    cursor: &mut ByteCharIndexCursor,
) -> PyResult<()> {
    if let Ok(parse_result) = result.cast::<ParseResult>() {
        parse_result
            .borrow_mut()
            .spans_as_char_indices_with_cursor(haystack, cursor);
    } else {
        result
            .getattr("_raw")?
            .cast_into::<crate::match_rs::Match>()?
            .borrow_mut()
            .spans_as_char_indices_with_cursor(haystack, cursor);
    }
    Ok(())
}

/// Convert a single optional result at the Python API boundary.
pub(crate) fn normalize_optional_python_result_spans(
    result: Option<Py<PyAny>>,
    haystack: &str,
) -> PyResult<Option<Py<PyAny>>> {
    if let Some(result) = &result {
        if !haystack.is_ascii() {
            Python::attach(|py| normalize_python_result_spans(result.bind(py), haystack))?;
        }
    }
    Ok(result)
}

/// Convert spans for ordered, non-overlapping results with one source cursor.
pub(crate) fn normalize_python_results_spans(
    py: Python<'_>,
    results: &[Py<PyAny>],
    haystack: &str,
) -> PyResult<()> {
    if haystack.is_ascii() || results.is_empty() {
        return Ok(());
    }

    let mut cursor = ByteCharIndexCursor::default();
    for result in results {
        normalize_python_result_spans_with_cursor(result.bind(py), haystack, &mut cursor)?;
    }
    Ok(())
}

#[pymethods]
impl ParseResult {
    // A converter can return another ParseResult, including one shared with
    // the caller. Let the GC follow each native edge without moving values
    // out of an object which may still be in use.
    fn __traverse__(&self, visit: PyVisit<'_>) -> Result<(), PyTraverseError> {
        visit.call(&self.pattern_name)?;
        visit.call(&self.python_values)?;
        for value in self.fixed.iter().chain(self.named.values()) {
            visit.call(value)?;
        }
        if let Some(children) = &self.children {
            for child in children.values() {
                visit.call(child)?;
            }
        }
        Ok(())
    }

    fn __clear__(&mut self) {
        self.pattern_name = None;
        self.python_values = None;
        self.fixed.clear();
        self.named.clear();
        self.children = None;
    }

    #[getter]
    fn named<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        (&self.values(py)?.named).into_pyobject(py)
    }

    #[new]
    #[pyo3(signature = (fixed, named, span=None))]
    fn new_py(
        fixed: Vec<Py<PyAny>>,
        named: HashMap<String, Py<PyAny>>,
        span: Option<(usize, usize)>,
    ) -> Self {
        Self::new(fixed, named, span.unwrap_or((0, 0)))
    }

    #[getter]
    fn fixed(&self) -> PyResult<Py<PyAny>> {
        Python::attach(|py| {
            let view = self.values(py)?;
            let items: Vec<_> = view.fixed.iter().map(|obj| obj.bind(py)).collect();
            let tuple = PyTuple::new(py, items)?;
            Ok(tuple.into())
        })
    }

    #[getter]
    fn span(&self) -> (usize, usize) {
        self.span
    }

    #[getter]
    fn start(&self) -> usize {
        self.span.0
    }

    #[getter]
    fn end(&self) -> usize {
        self.span.1
    }

    fn __repr__(&self, py: Python<'_>) -> PyResult<String> {
        self.values(py)?.format_display(py)
    }

    fn __str__(&self, py: Python<'_>) -> PyResult<String> {
        self.values(py)?.format_display(py)
    }

    fn __getitem__(&self, key: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
        Python::attach(|py| {
            let view = self.values(py)?;
            // Try to extract as slice first
            if let Ok(slice) = key.cast::<PySlice>() {
                let len = view.fixed.len() as isize;
                let indices = slice.indices(len)?;

                let mut result = Vec::new();
                let mut idx = indices.start;
                for _ in 0..indices.slicelength {
                    if idx >= 0 && (idx as usize) < view.fixed.len() {
                        result.push(view.fixed[idx as usize].bind(py));
                    }
                    idx += indices.step;
                }

                let tuple = PyTuple::new(py, result)?;
                Ok(tuple.into())
            } else if let Some(idx) = positional_index(key)? {
                view.fixed_at(idx)
                    .map(|obj| obj.clone_ref(py))
                    .ok_or_else(|| PyIndexError::new_err("Index out of range"))
            } else if let Ok(name) = key.extract::<String>() {
                view.named
                    .get(&name)
                    .map(|obj| obj.clone_ref(py))
                    .ok_or_else(|| {
                        PyErr::new::<pyo3::exceptions::PyKeyError, _>(format!(
                            "Key '{}' not found",
                            name
                        ))
                    })
            } else {
                Err(PyTypeError::new_err("Key must be int, str, or slice"))
            }
        })
    }

    fn __contains__(&self, key: &Bound<'_, PyAny>) -> PyResult<bool> {
        Python::attach(|py| {
            let view = self.values(py)?;
            if let Ok(Some(idx)) = positional_index(key) {
                Ok(view.fixed_at(idx).is_some())
            } else if let Ok(name) = key.extract::<String>() {
                Ok(view.named.contains_key(&name))
            } else {
                Ok(false)
            }
        })
    }

    #[getter]
    /// Map capture paths to half-open character spans in this result's input.
    fn path_spans<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        let output = PyDict::new(py);
        self.collect_path_spans(&output, &mut Vec::new(), 0)?;
        Ok(output)
    }

    /// Return every character span for a named field in capture order.
    /// Missing or omitted fields return an empty list.
    fn spans_for(&self, name: &str) -> Vec<(usize, usize)> {
        if name.parse::<usize>().is_ok() {
            return Vec::new();
        }
        self.field_spans.occurrences(name).to_vec()
    }

    #[getter]
    fn field_spans(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        let dict = pyo3::types::PyDict::new(py);
        for (key, value) in self.field_spans.primary(Occurrence::First) {
            if key.parse::<usize>().is_ok() {
                continue;
            }
            let py_value = PyTuple::new(py, [value.0, value.1])?;
            dict.set_item(key, py_value)?;
        }
        dict.into_py_any(py)
    }

    #[getter]
    fn spans(&self) -> PyResult<Py<PyAny>> {
        Python::attach(|py| {
            let dict = pyo3::types::PyDict::new(py);
            for (key, value) in self.field_spans.primary(Occurrence::First) {
                let py_key: Py<PyAny> = if let Ok(idx) = key.parse::<usize>() {
                    idx.into_py_any(py)?
                } else {
                    key.clone().into_py_any(py)?
                };
                let py_value = PyTuple::new(py, [value.0, value.1])?;
                dict.set_item(py_key.bind(py), py_value)?;
            }
            dict.into_py_any(py)
        })
    }
}
