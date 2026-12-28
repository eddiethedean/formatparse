use fancy_regex::Captures;
use formatparse_core::{FieldSpec, FieldType};
use pyo3::prelude::*;
use std::collections::HashMap;

use crate::parser::format_parser::CompiledFields;
use crate::result::{ChildCaptures, ParseResult};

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

    /// Record each parser-produced child before dictionary insertion. A later
    /// bracketed field can replace the value at the same dictionary root.
    pub(crate) fn convert_capture(
        &self,
        py: Python<'_>,
        i: usize,
        text: &str,
        converters: &HashMap<String, Py<PyAny>>,
        children: &mut ChildCaptures,
    ) -> PyResult<Option<Py<PyAny>>> {
        if let Some(parser) = &self.nested_parsers[i] {
            let Some(child) = parser.parse_nested_capture(py, text, converters)? else {
                return Ok(None);
            };
            children.insert(self.child_keys[&i].clone(), child.clone_ref(py));
            return Ok(Some(child.into_any()));
        }

        let spec = &self.field_specs[i];
        let value = crate::types::conversion::convert_value(spec, text, py, converters)?;
        // A deferred override can return an unrelated ParseResult of exactly
        // the same length. Only the actual composed parser owns child spans.
        let FieldType::Custom(name) = &spec.field_type else {
            return Ok(Some(value));
        };
        if let (Some(key), Some(converter), Ok(child)) = (
            self.child_keys.get(&i),
            converters.get(name),
            value.bind(py).cast::<ParseResult>(),
        ) {
            let composed = py.import("formatparse.custom")?.getattr("ComposedType")?;
            if converter.bind(py).get_type().is(&composed) {
                children.insert(key.clone(), child.clone().unbind());
            }
        }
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
