use fancy_regex::Captures;
use formatparse_core::{FieldSpec, FieldType};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::PyType;
use std::collections::HashMap;

use crate::match_rs::Evaluation;
use crate::parser::format_parser::{CompiledFields, FormatParser};
use crate::result::{ChildCaptures, ParseResult};
use crate::types::conversion::{convert_value, converter_key};

impl CompiledFields {
    pub(crate) fn capture<'a>(
        &self,
        captures: &'a Captures<'a, str>,
        i: usize,
    ) -> Option<fancy_regex::Match<'a>> {
        let group = self.capture_indices[i];
        // Only positional alignment uses the unpadded inner group. Named
        // fields have always included their padding in the outer capture.
        if self.field_names[i].is_none() && self.field_specs[i].has_alignment_capture() {
            captures.get(group + 1).or_else(|| captures.get(group))
        } else {
            captures.get(group)
        }
    }

    /// Full parsing may leave the last group empty as a marker for the remaining text.
    pub(crate) fn capture_text<'a>(
        &self,
        captures: &'a Captures<'a, str>,
        i: usize,
        string: &'a str,
        capture_remainder: bool,
    ) -> Option<&'a str> {
        let cap = self.capture(captures, i)?;
        Some(if capture_remainder && i + 1 == self.field_count {
            &string[cap.start()..]
        } else {
            cap.as_str()
        })
    }

    /// Read the same fragments in pattern order from live or saved captures.
    pub(crate) fn merged_datetime<'a>(
        &self,
        py: Python<'_>,
        leader: usize,
        text_at: impl Fn(usize) -> Option<&'a str>,
        case_sensitive: bool,
    ) -> PyResult<Option<Py<PyAny>>> {
        let mut parts = Vec::new();
        for (i, group) in self.strftime_leader.iter().enumerate() {
            if *group != Some(leader) {
                continue;
            }
            let spec = &self.field_specs[i];
            let (Some(fmt), Some(text)) = (&spec.strftime_format, text_at(i)) else {
                return Ok(None);
            };
            if !crate::types::conversion::validate_alignment_precision_for_capture(
                spec,
                text,
                case_sensitive,
            ) {
                return Ok(None);
            }
            parts.push((fmt.clone(), text.to_owned()));
        }
        crate::datetime::parse_merged_strftime_datetime(py, &parts).map(Some)
    }
}

/// Subclasses that override __call__ are ordinary converters. Their results
/// need not describe the input capture or even come from the stored parser.
fn is_composed(converter: &Bound<'_, PyAny>) -> PyResult<bool> {
    // Check the class without re-importing it on every custom conversion.
    static COMPOSED: PyOnceLock<Py<PyType>> = PyOnceLock::new();
    let composed = COMPOSED.import(converter.py(), "formatparse.custom", "ComposedType")?;
    let ty = converter.get_type();
    Ok(ty.is(composed)
        || (ty.is_subclass(composed)? && ty.getattr("__call__")?.is(composed.getattr("__call__")?)))
}

impl super::CapturedMatchContext<'_> {
    /// Record each parser-produced child before dictionary insertion. A later
    /// bracketed field can replace the value at the same dictionary root.
    pub(crate) fn convert_capture(
        &self,
        i: usize,
        position: usize,
        text: &str,
        start: usize,
        children: &mut ChildCaptures,
    ) -> PyResult<Option<Py<PyAny>>> {
        let py = self.py;
        let converters = self.custom_converters;
        let span_key = || {
            self.fields.field_names[i]
                .clone()
                .unwrap_or_else(|| position.to_string())
        };
        if let Some(parser) = &self.fields.nested_parsers[i] {
            let Some(child) = parser
                .parse_nested_capture(text, self)
                .inspect_err(|_| self.evaluation.nested_failure(span_key(), start))?
            else {
                return Ok(None);
            };
            children.insert(span_key(), child.clone_ref(py));
            return Ok(Some(child.into_any()));
        }

        let spec = &self.fields.field_specs[i];
        // Inspect only the active converter, since it can differ from the one
        // that supplied the regex. Propagate child matching errors unchanged.
        let converter = if converters.is_empty() {
            None
        } else {
            converters.get(converter_key(spec)).map(|c| c.bind(py))
        };
        if let (Evaluation::Eager(state), Some(converter)) = (self.evaluation, converter) {
            if is_composed(converter)? {
                let binding = converter.getattr("_binding")?;
                let parser = binding.getattr("parser")?;
                let bindings = binding.getattr("converters")?.extract::<Option<_>>()?;
                let child = state
                    .parse_composed(
                        parser.cast::<FormatParser>()?,
                        bindings.as_ref(),
                        text,
                        self,
                    )
                    .inspect_err(|_| self.evaluation.nested_failure(span_key(), start))?;
                let Some(child) = child else {
                    // ComposedType.__call__ rejects a mismatched child.
                    let message = converter
                        .getattr("_mismatch_message")?
                        .extract::<String>()?;
                    self.conversion_failed(i, position, Some((start, start + text.len())));
                    return Err(pyo3::exceptions::PyValueError::new_err(message));
                };
                children.insert(
                    span_key(),
                    child.bind(py).cast::<ParseResult>()?.clone().unbind(),
                );
                return Ok(Some(child));
            }
        }
        let value =
            convert_value(spec, text, py, converters, self.case_sensitive).inspect_err(|_| {
                self.conversion_failed(i, position, Some((start, start + text.len())));
            })?;
        Ok(Some(value))
    }
}

/// `entry[i] == Some(L)` when field `i` merges with others under the same flat name `L`
/// (smallest index in the group). Issue #4 / parse#197.
pub(crate) fn strftime_merge_leader_per_field(
    field_specs: &[FieldSpec],
    field_names: &[Option<String>],
) -> Vec<Option<usize>> {
    let n = field_specs.len();
    let mut out = vec![None; n];
    let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, spec) in field_specs.iter().enumerate() {
        if !matches!(spec.field_type, FieldType::DateTimeStrftime) {
            continue;
        }
        if spec.strftime_format.is_none() {
            continue;
        }
        let Some(name) = field_names.get(i).and_then(|x| x.as_ref()) else {
            continue;
        };
        if name.contains('[') {
            continue;
        }
        by_name.entry(name.clone()).or_default().push(i);
    }
    for indices in by_name.into_values() {
        if indices.len() < 2 {
            continue;
        }
        let leader = *indices.iter().min().unwrap();
        for idx in indices {
            out[idx] = Some(leader);
        }
    }
    out
}
