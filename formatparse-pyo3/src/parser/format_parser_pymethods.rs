use super::input::validate_input;
use super::unencoded::Unencoded;
use crate::error;
use crate::match_rs::Evaluation;
use crate::parser::findall_iter::FindallIter;
use crate::parser::format_parser::{Converters, FormatParser};
use crate::pattern_cache::get_or_create_normalized_parser;
use fancy_regex::Regex;
use formatparse_core::count_capturing_groups;
use formatparse_core::{FieldSpec, FieldType};
use once_cell::sync::Lazy;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::{PyAnyMethods, PyBytes, PyDict, PyList, PyString, PyTuple};
use pyo3::IntoPyObjectExt;
use std::collections::HashMap;
use std::sync::Arc;

pub(crate) fn merge_call_extra_types(
    py: Python<'_>,
    stored: &Option<HashMap<String, Py<PyAny>>>,
    provided: Option<HashMap<String, Py<PyAny>>>,
) -> PyResult<Option<HashMap<String, Py<PyAny>>>> {
    let mut merged = if let Some(ref stored) = stored {
        stored
            .iter()
            .map(|(k, v)| (k.clone(), v.clone_ref(py)))
            .collect()
    } else {
        HashMap::new()
    };
    if let Some(provided) = provided {
        merged.extend(provided);
    }
    Ok(Some(merged))
}

impl FormatParser {
    fn capture_descriptors<'py>(
        &self,
        py: Python<'py>,
        path: &mut Vec<Py<PyAny>>,
        converters: Option<&HashMap<String, Py<PyAny>>>,
    ) -> PyResult<Bound<'py, PyList>> {
        let specs = formatparse_core::parser::pattern::field_format_specs(&self.pattern)
            .map_err(super::pattern::pattern_compile_error_to_py)?;
        let list = PyList::empty(py);
        let mut occurrences = HashMap::new();
        let mut position = 0usize;
        for (i, raw) in specs.iter().enumerate() {
            let field = PyDict::new(py);
            let prefix = path.len();
            let name = &self.fields.field_names[i];
            let optional = self.optional.as_ref().is_some_and(|opt| opt.contains(name));
            if let Some(key) = name {
                field.set_item("key", key)?;
                crate::result::append_capture_path(py, path, key)?;
                let count = occurrences.entry(key).or_insert(0usize);
                field.set_item("occurrence", *count)?;
                *count += 1;
            } else {
                field.set_item("key", position)?;
                path.push(position.into_py_any(py)?);
                field.set_item("occurrence", 0)?;
                position += 1;
            }
            field.set_item(
                "path",
                PyTuple::new(py, path.iter().map(|key| key.bind(py)))?,
            )?;
            field.set_item("optional", optional)?;
            field.set_item("format_spec", if optional { "" } else { raw.as_str() })?;

            let spec = &self.fields.field_specs[i];
            if let Some(child) = &self.fields.nested_parsers[i] {
                field.set_item("children", child.capture_descriptors(py, path, converters)?)?;
            } else if matches!(spec.field_type, FieldType::Custom(_))
                || (self.fields.strftime_leader[i].is_none()
                    && converters.is_some_and(|types| {
                        types.contains_key(crate::types::conversion::converter_key(spec))
                    }))
            {
                // A converter can return any shape. Do not inspect Python
                // attributes or invoke it to guess which keys it will produce.
                field.set_item("children", py.None())?;
            } else {
                field.set_item("children", PyList::empty(py))?;
            }
            path.truncate(prefix);
            list.append(field)?;
        }
        Ok(list)
    }

    // Keep converter merging and the general match path out of the
    // short path for a literal mismatch.
    #[inline(never)]
    fn with_compiled<T>(
        &self,
        py: Python<'_>,
        extra_types: Option<Converters>,
        run: impl FnOnce(&Self, Option<&Converters>) -> PyResult<T>,
    ) -> PyResult<T> {
        let merged;
        let (converters, function) = if extra_types.is_some() {
            // An override can replace the function with an arbitrary callable.
            merged = merge_call_extra_types(py, &self.stored_extra_types, extra_types)?;
            (merged.as_ref(), None)
        } else {
            (
                self.stored_extra_types.as_ref(),
                self.function_pattern.as_ref(),
            )
        };
        let cached = match (function, converters) {
            (Some(function), Some(types)) => function.refresh(py, self, types)?,
            _ => self.refreshed(converters)?,
        };
        run(cached.as_deref().unwrap_or(self), converters)
    }

    fn refreshed(&self, converters: Option<&Converters>) -> PyResult<Option<Arc<Self>>> {
        if crate::pattern_cache::uses_time_locale(&self.pattern) {
            return get_or_create_normalized_parser(&self.pattern, converters).map(Some);
        }
        match converters {
            Some(types) => crate::pattern_cache::refresh_converters(self, types),
            None => Ok(None),
        }
    }

    /// Both compiled calls and composed captures use the child's own converters
    /// and refresh cached regexes when converter metadata or LC_TIME can change.
    pub(crate) fn parse_compiled(
        &self,
        string: &str,
        case_sensitive: bool,
        converters: Option<&HashMap<String, Py<PyAny>>>,
        evaluation: &Evaluation,
    ) -> PyResult<Option<Py<PyAny>>> {
        let cached = self.refreshed(converters)?;
        let parser = cached.as_deref().unwrap_or(self);
        let result =
            parser.parse_with_evaluation(string, case_sensitive, converters, evaluation)?;
        crate::result::normalize_optional_python_result_spans(result, string)
    }

    pub(super) fn parse_validated(
        &self,
        string: &str,
        case_sensitive: bool,
        converters: Option<&Converters>,
        evaluate_result: bool,
    ) -> PyResult<Option<Py<PyAny>>> {
        let evaluation = Evaluation::new(evaluate_result, converters)?;
        self.parse_compiled(string, case_sensitive, converters, &evaluation)
            .map_err(|err| evaluation.annotate(err, string, Some(0)))
    }
}

fn field_type_validation_tag(spec: &FieldSpec) -> String {
    match &spec.field_type {
        FieldType::String => "s".to_string(),
        FieldType::Integer => "d".to_string(),
        FieldType::Float => crate::types::conversion::converter_key(spec).to_string(),
        FieldType::Boolean => "b".to_string(),
        FieldType::Letters => "l".to_string(),
        FieldType::Word => "w".to_string(),
        FieldType::NonLetters => "W".to_string(),
        FieldType::NonWhitespace => "S".to_string(),
        FieldType::NonDigits => "D".to_string(),
        FieldType::Custom(name) => name.clone(),
        FieldType::Nested => "s".to_string(),
        FieldType::Multiline | FieldType::IndentBlock => "s".to_string(),
        FieldType::BracedContent => "s".to_string(),
        FieldType::NumberWithThousands => "n".to_string(),
        FieldType::Scientific => "e".to_string(),
        FieldType::GeneralNumber => "g".to_string(),
        FieldType::Percentage => "%".to_string(),
        FieldType::DateTimeISO => "ti".to_string(),
        FieldType::DateTimeRFC2822 => "te".to_string(),
        FieldType::DateTimeGlobal => "tg".to_string(),
        FieldType::DateTimeUS => "ta".to_string(),
        FieldType::DateTimeCtime => "tc".to_string(),
        FieldType::DateTimeHTTP => "th".to_string(),
        FieldType::DateTimeTime => "tt".to_string(),
        FieldType::DateTimeSystem => "ts".to_string(),
        FieldType::DateTimeStrftime => "%".to_string(),
    }
}

#[pymethods]
impl FormatParser {
    #[new]
    #[pyo3(signature = (pattern=None, extra_types=None))]
    fn new_py(
        pattern: Option<&str>,
        extra_types: Option<HashMap<String, Py<PyAny>>>,
    ) -> PyResult<Self> {
        match pattern {
            Some(p) => Self::new_with_extra_types(p, extra_types),
            None => {
                // Unpickling creates this placeholder before __setstate__ runs.
                static EMPTY_REGEX: Lazy<Arc<Regex>> =
                    Lazy::new(|| Arc::new(Regex::new("^$").expect("valid empty regex")));
                Ok(Self {
                    optional: None,
                    pattern: String::new(),
                    source: Default::default(),
                    group_counts: Default::default(),
                    regex: Arc::clone(&EMPTY_REGEX),
                    regex_str: String::new(),
                    capture_remainder: false,
                    regex_case_insensitive: None,
                    search_regex: Arc::clone(&EMPTY_REGEX),
                    search_regex_case_insensitive: None,
                    fields: Default::default(),
                    name_mapping: HashMap::new(),
                    function_pattern: None,
                    input_validation: Default::default(),
                    stored_extra_types: None,
                    allows_empty_default_string_match: false,
                })
            }
        }
    }

    /// Parse a string using this compiled pattern.
    ///
    /// Merges ``extra_types`` from compile time with any ``extra_types`` passed here
    /// (call-time wins on duplicate keys).
    #[pyo3(signature = (string, case_sensitive=false, extra_types=None, evaluate_result=true))]
    #[inline]
    fn parse(
        &self,
        py: Python<'_>,
        string: &Bound<'_, PyString>,
        case_sensitive: bool,
        extra_types: Option<HashMap<String, Py<PyAny>>>,
        evaluate_result: bool,
    ) -> PyResult<Option<Py<PyAny>>> {
        // Encoding a long non-ASCII row costs far more than finding that it
        // starts wrong. This parser's filter is only a hint here because a
        // converter's pattern may have changed.
        let unencoded = Unencoded::new(string);
        let mut mismatch = false;
        let rejected = unencoded.as_ref().is_some_and(|row| {
            mismatch = self.literal_mismatch_chars(row, case_sensitive);
            (mismatch || self.field_start_mismatch(row)) && row.has_valid_text()
        });
        // Empty input needs no UTF-8 conversion or validation. Still run
        // the parser since a converter or an optional field can match it.
        let text = if rejected {
            None
        } else if string.is(pyo3::intern!(py, "")) {
            Some("")
        } else {
            Some(self.input_validation.check(string)?)
        };
        // A fixed literal can rule out the match, but a changed converter
        // must still report invalid metadata, even on a rejected row.
        if let Some(text) = text {
            mismatch = self.literal_mismatch(text, case_sensitive);
        }
        if mismatch && extra_types.is_none() {
            if let (Some(function), Some(types)) =
                (&self.function_pattern, &self.stored_extra_types)
            {
                function.validate_miss(py, self, types)?;
                return Ok(None);
            }
        }
        self.with_compiled(py, extra_types, |parser, converters| {
            if mismatch {
                return Ok(None);
            }
            let string = match (text, &unencoded) {
                (Some(text), _) => text,
                (None, Some(row)) if parser.field_start_mismatch(row) => return Ok(None),
                (None, _) => string.to_str()?,
            };
            let result =
                parser.parse_internal(string, case_sensitive, converters, evaluate_result)?;
            crate::result::normalize_optional_python_result_spans(result, string)
        })
    }

    /// Return whether the entire string matches without evaluating field values.
    /// A structurally valid date, for example, may still fail conversion.
    #[pyo3(signature = (string, case_sensitive=false, extra_types=None))]
    fn is_match(
        &self,
        py: Python<'_>,
        string: &str,
        case_sensitive: bool,
        extra_types: Option<Converters>,
    ) -> PyResult<bool> {
        validate_input(string)?;
        self.with_compiled(py, extra_types, |parser, converters| {
            parser.matches_full(string, case_sensitive, converters)
        })
    }

    /// Count non-overlapping structural matches using the search rules of ``findall_iter``.
    #[pyo3(signature = (string, case_sensitive=false, extra_types=None))]
    fn count_matches(
        &self,
        py: Python<'_>,
        string: &str,
        case_sensitive: bool,
        extra_types: Option<Converters>,
    ) -> PyResult<usize> {
        validate_input(string)?;
        self.with_compiled(py, extra_types, |parser, converters| {
            parser.count_structural(string, case_sensitive, converters)
        })
    }

    /// Return one full-string match boolean per input, in order.
    /// Pass an iterable of strings. A single string or bytes object raises ``TypeError``.
    #[pyo3(signature = (strings, case_sensitive=false, extra_types=None))]
    fn match_mask(
        &self,
        strings: &Bound<'_, PyAny>,
        case_sensitive: bool,
        extra_types: Option<Converters>,
    ) -> PyResult<Vec<bool>> {
        if strings.is_instance_of::<PyString>() || strings.is_instance_of::<PyBytes>() {
            return Err(pyo3::exceptions::PyTypeError::new_err(
                "expected a sequence of strings, not a single str",
            ));
        }
        let items = strings.try_iter()?;
        self.with_compiled(strings.py(), extra_types, |parser, converters| {
            items
                .map(|item| {
                    let item = item?;
                    let string = item.extract::<std::borrow::Cow<'_, str>>()?;
                    validate_input(&string)?;
                    parser.matches_full(&string, case_sensitive, converters)
                })
                .collect()
        })
    }

    /// Get the list of named field names (returns normalized names for compatibility)
    #[getter]
    fn named_fields(&self) -> Vec<String> {
        // Return normalized names (without hyphens/dots) for compatibility with original parse library
        self.fields
            .normalized_names
            .iter()
            .filter_map(|n| n.clone())
            .collect()
    }

    /// Capture keys, paths and nested fields in pattern order, without matching.
    #[getter]
    fn capture_metadata<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyList>> {
        // compile() binds the caller's converters only on the root of a cached layout.
        self.capture_descriptors(py, &mut Vec::new(), self.stored_extra_types.as_ref())
    }

    /// Per-field layout for bidirectional validation (name, type tag, width, precision).
    #[getter]
    fn field_constraints(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        let list = PyList::empty(py);
        for (i, spec) in self.fields.field_specs.iter().enumerate() {
            let dict = PyDict::new(py);
            match self.fields.field_names.get(i).and_then(|n| n.as_deref()) {
                Some(name) => dict.set_item("name", name)?,
                None => dict.set_item("name", py.None())?,
            }
            dict.set_item("type", field_type_validation_tag(spec))?;
            match spec.width {
                Some(w) => dict.set_item("width", w as i64)?,
                None => dict.set_item("width", py.None())?,
            }
            match spec.precision {
                Some(p) => dict.set_item("precision", p as i64)?,
                None => dict.set_item("precision", py.None())?,
            }
            list.append(dict)?;
        }
        list.into_py_any(py)
    }

    /// Keep the converter bindings on the Python ComposedType, where the GC
    /// can follow cycles. The caller's parser must retain its own bindings.
    fn _for_composition(slf: PyRef<'_, Self>) -> PyResult<(Py<Self>, Option<Converters>)> {
        if slf.stored_extra_types.is_none() {
            return Ok((slf.into(), None));
        }
        let mut child = (*slf).clone();
        let types = child.stored_extra_types.take();
        Ok((Py::new(slf.py(), child)?, types))
    }

    /// Raw regex body for this pattern (no ``^``/``$``, no ``(?s)`` prefix).
    ///
    /// Intended for **composition** (GitHub issue #7): embed this string as a custom
    /// type’s ``pattern`` when building a parent pattern via ``extra_types``. Do not use
    /// :meth:`_expression` for that purpose; it applies display-oriented transforms that are
    /// not guaranteed to be valid regex fragments.
    #[getter]
    fn regex_subpattern(slf: PyRef<'_, Self>) -> PyResult<Py<PyAny>> {
        let py = slf.py();
        let pattern = slf.regex_str.clone();
        let custom = match py.import("formatparse.custom") {
            Ok(module) => module,
            Err(error) if error.is_instance_of::<pyo3::exceptions::PyModuleNotFoundError>(py) => {
                return Ok(PyString::new(py, &pattern).into_any().unbind());
            }
            Err(error) => return Err(error),
        };
        // A manually embedded regex only needs the compiled layout. Retaining
        // its bound converters here can hide a cycle from Python's collector.
        let (layout, _) = Self::_for_composition(slf)?;
        Ok(custom
            .getattr("_RegexSubpattern")?
            .call1((pattern, layout))?
            .unbind())
    }

    /// Number of capturing groups in :meth:`regex_subpattern`.
    ///
    /// Use as ``regex_group_count`` on a converter object when composing (see
    /// :func:`formatparse.composed_type`).
    #[getter]
    fn regex_capturing_group_count(&self) -> usize {
        count_capturing_groups(&self.regex_str)
    }

    /// Get the internal regex expression string (for testing)
    /// Returns a canonical format with literal spaces instead of \s+ for compatibility
    #[getter]
    fn _expression(&self) -> String {
        let mut result = self.regex_str.clone();

        // Replace \s+ between capturing groups with literal spaces for canonical format
        // This matches the original parse library's _expression format
        result = result.replace(r")\s+(", ") (");
        // Also replace )\s*( with ) ( for backward compatibility
        result = result.replace(r")\s*(", ") (");

        // Display the canonical parse spelling for unqualified fixed-point fields.
        result = result.replace(
            r"([-+ ]?(?:(?:\d+\.\d+|\.\d+|\d+\.)(?:[eE][+-]?\d+)?|nan|NAN|inf|INF))",
            r"([-+ ]?(?:\d*\.\d+|nan|NAN|inf|INF))",
        );

        // For alignment patterns like {:>} that produce "( *(.+?))", we need to unwrap
        // the outer capturing group to get " *(.+?)" (no outer wrapper)
        // Only do this for patterns that start with "(" and end with ")" and contain nested groups
        if result.starts_with("(") && result.ends_with(")") {
            let inner = &result[1..result.len() - 1];
            // Check if inner already starts with a space and contains a capturing group
            if inner.starts_with(" *(") && inner.ends_with(")") {
                // This is a simple wrapper, unwrap it
                result = inner.to_string();
            }
        }

        result
    }

    /// Get the format object for formatting values into the pattern
    #[getter]
    fn format(&self) -> Format {
        Format {
            pattern: self.pattern.clone(),
        }
    }

    /// Search for the pattern in a string.
    ///
    /// Merges ``extra_types`` from compile time with any ``extra_types`` passed here
    /// (call-time wins on duplicate keys), same as :meth:`parse`.
    #[pyo3(signature = (string, case_sensitive=true, extra_types=None, evaluate_result=true))]
    fn search(
        &self,
        string: &str,
        case_sensitive: bool,
        extra_types: Option<HashMap<String, Py<PyAny>>>,
        evaluate_result: bool,
    ) -> PyResult<Option<Py<PyAny>>> {
        validate_input(string)?;

        let merged_extra_types =
            Python::attach(|py| merge_call_extra_types(py, &self.stored_extra_types, extra_types))?;
        let parser = get_or_create_normalized_parser(&self.pattern, merged_extra_types.as_ref())?;
        let result =
            parser.search_pattern(string, case_sensitive, merged_extra_types, evaluate_result)?;
        crate::result::normalize_optional_python_result_spans(result, string)
    }

    /// Yield non-overlapping matches from ``string`` one at a time.
    ///
    /// Same matching rules as :func:`findall`, but each ``__next__`` converts at most one
    /// match, lowering peak memory when you stream results. This does **not** read
    /// arbitrary file chunks with backtracking; pair with line-based file iteration only
    /// when matches cannot span line breaks (see GitHub issue #13).
    #[pyo3(signature = (string, case_sensitive=false, extra_types=None, evaluate_result=true, max_matches=None))]
    fn findall_iter(
        &self,
        py: Python<'_>,
        string: &str,
        case_sensitive: bool,
        extra_types: Option<HashMap<String, Py<PyAny>>>,
        evaluate_result: bool,
        max_matches: Option<usize>,
    ) -> PyResult<Py<PyAny>> {
        validate_input(string)?;

        let merged_extra_types =
            Python::attach(|py| merge_call_extra_types(py, &self.stored_extra_types, extra_types))?;
        let parser = get_or_create_normalized_parser(&self.pattern, merged_extra_types.as_ref())?;
        FindallIter::new(
            parser,
            string.to_string(),
            case_sensitive,
            evaluate_result,
            merged_extra_types.unwrap_or_default(),
            max_matches,
        )?
        .into_iterator(py)
    }

    /// Restore normalized pattern state without treating it as raw source again.
    ///
    /// Custom type converters cannot be serialized reliably; use
    /// ``compile(pattern, extra_types=...)`` after unpickling if you need them.
    fn __reduce__(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        (
            py.get_type::<Self>(),
            PyTuple::empty(py),
            self.__getstate__(py)?,
        )
            .into_py_any(py)
    }

    /// Pickle state: pattern string only (see class doc for ``extra_types``).
    fn __getstate__(&self, py: Python) -> PyResult<Py<PyAny>> {
        use pyo3::types::PyDict;
        let state = PyDict::new(py);
        state.set_item("pattern", &self.pattern)?;
        state.into_py_any(py)
    }

    /// Restore from pickle state (pattern only; ``extra_types`` are not recovered).
    fn __setstate__(&mut self, _py: Python, state: &Bound<'_, PyAny>) -> PyResult<()> {
        use pyo3::types::PyDict;
        let dict = state.cast::<PyDict>()?;
        let pattern: String = dict
            .get_item("pattern")?
            .ok_or_else(|| error::missing_field_error("pattern"))?
            .extract()?;

        crate::pattern_normalize::reject_null_bytes(&pattern)?;
        formatparse_core::validate_pattern_length(&pattern).map_err(PyValueError::new_err)?;
        let cached = get_or_create_normalized_parser(&pattern, None)?;
        *self = (*cached).clone();
        // An empty extra_types map shares the same cache key as None.
        self.stored_extra_types = None;
        Ok(())
    }
}

/// Format object that formats values into a pattern string
#[pyclass]
pub struct Format {
    pattern: String,
}

#[pymethods]
impl Format {
    /// Format values into the pattern string using Python's format() method
    fn format(&self, py: Python, args: &Bound<'_, PyAny>) -> PyResult<String> {
        // Use Python's string format method to format values into the pattern
        let pattern_obj = PyString::new(py, &self.pattern);
        let format_method = pattern_obj.getattr("format")?;

        // Call format with the args (can be a single value, tuple, or *args)
        let result = if let Ok(tuple) = args.cast::<PyTuple>() {
            format_method.call1(tuple)?
        } else {
            // Single argument
            format_method.call1((args,))?
        };
        result.extract()
    }
}
