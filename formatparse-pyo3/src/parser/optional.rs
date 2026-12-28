//! Whole-string optional layouts. Only compile shorter patterns on demand, with
//! the same compiler as explicit alternatives.
use super::matching::{capture::extract_capture, LayoutMatch};
use super::FormatParser;
use formatparse_core::parser::pattern::parse_field;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::{Arc, Mutex};

const MAX_LAYOUTS: usize = 64;

pyo3::create_exception!(
    _formatparse,
    OptionalFieldLimitError,
    pyo3::exceptions::PyRuntimeError,
    "Raised when matching one input would require more than 64 optional field layouts."
);

struct Field {
    range: Range<usize>,
    optional: bool,
}

pub(crate) struct OptionalFields {
    fields: Vec<Field>,
    names: HashSet<String>,
    // Layout order is input-independent. The parser owns its shorter layouts (at
    // most MAX_LAYOUTS - 1) so they live as long as it does. Going through the
    // shared LRU would evict layouts in active use and other callers' patterns.
    layouts: Mutex<Vec<Option<Arc<FormatParser>>>>,
}

impl OptionalFields {
    pub fn compile(pattern: &str) -> PyResult<Option<Self>> {
        if !pattern.contains("?}") {
            return Ok(None);
        }
        let mut fields = Vec::new();
        let mut names = HashSet::new();
        let mut required = HashSet::new();
        let mut rest = pattern;
        while let Some(index) = rest.find('{') {
            rest = &rest[index + 1..];
            if let Some(after_escape) = rest.strip_prefix('{') {
                rest = after_escape;
                continue;
            }
            // Use the core grammar so nested specs and lookarounds stay intact.
            let start = pattern.len() - rest.len() - 1;
            let mut chars = rest.chars().peekable();
            let (_, name) =
                parse_field(&mut chars, 0).map_err(super::pattern::pattern_compile_error_to_py)?;
            chars.next(); // closing brace, already validated by the compiler
            let end = pattern.len() - chars.map(char::len_utf8).sum::<usize>();
            rest = &pattern[end..];
            let optional = name.as_ref().is_some_and(|n| {
                !n.contains(['[', ']', '.'])
                    && !n.chars().all(|c| c.is_ascii_digit())
                    && pattern[start + 1..end - 1].strip_suffix('?') == Some(n.as_str())
            });
            if let Some(name) = name {
                if optional {
                    if !names.insert(name) {
                        return Err(PyValueError::new_err("Optional field names must be unique"));
                    }
                } else {
                    required.insert(name);
                }
            }
            fields.push(Field {
                range: start..end,
                optional,
            });
        }
        if !names.is_disjoint(&required) {
            return Err(PyValueError::new_err(
                "A field cannot be both required and optional",
            ));
        }
        Ok((!names.is_empty()).then_some(Self {
            fields,
            names,
            layouts: Mutex::default(),
        }))
    }

    fn layout(&self, pattern: &str, keep: &[usize]) -> String {
        let mut out = pattern[..self.fields[0].range.start].to_owned();
        let mut optional_index = 0;
        let mut first = true;
        let mut previous_end = 0;
        for field in &self.fields {
            let separator = &pattern[previous_end..field.range.start];
            previous_end = field.range.end;
            if field.optional {
                optional_index += 1;
                if keep.binary_search(&(optional_index - 1)).is_err() {
                    continue;
                }
            }
            if !first {
                out.push_str(separator);
            }
            first = false;
            if field.optional {
                out.push_str(&pattern[field.range.start..field.range.end - 2]);
                out.push('}');
            } else {
                out.push_str(&pattern[field.range.clone()]);
            }
        }
        out.push_str(&pattern[previous_end..]);
        out
    }

    fn candidate(
        &self,
        py: Python<'_>,
        index: usize,
        pattern: &str,
        keep: &[usize],
        extra_types: Option<&HashMap<String, Py<PyAny>>>,
    ) -> PyResult<Arc<FormatParser>> {
        let lock = || self.layouts.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(parser) = lock().get(index).cloned().flatten() {
            return Ok(parser);
        }
        let converters = extra_types.map(|m| {
            m.iter()
                .map(|(k, v)| (k.clone(), v.clone_ref(py)))
                .collect()
        });
        // Compiling can run Python code, so do not hold the lock here.
        let parser = Arc::new(FormatParser::from_normalized_pattern(
            self.layout(pattern, keep),
            converters,
        )?);
        let mut layouts = lock();
        if index >= layouts.len() {
            layouts.resize_with(index + 1, || None);
        }
        Ok(Arc::clone(layouts[index].get_or_insert(parser)))
    }

    pub(super) fn contains(&self, name: &Option<String>) -> bool {
        name.as_ref().is_some_and(|n| self.names.contains(n))
    }

    // Score raw captures before invoking converters. Python result spans can
    // omit dictionary paths or merge several fields into a single key.
    fn blank_required(
        &self,
        parser: &FormatParser,
        matched: &LayoutMatch<'_>,
        input_len: usize,
    ) -> usize {
        let fields = &parser.fields;
        let mut blanks = 0;
        let mut offset = 0;
        for (i, spec) in fields.field_specs.iter().enumerate() {
            if !self.contains(&fields.field_names[i]) {
                let empty = match matched {
                    LayoutMatch::EmptyDefaultStrings => true,
                    LayoutMatch::Regex(captures) => {
                        extract_capture(captures, i, &fields.normalized_names, spec, i + 1, offset)
                            .is_some_and(|cap| {
                                if parser.capture_remainder && i + 1 == fields.field_count {
                                    cap.start() == input_len
                                } else {
                                    cap.start() == cap.end()
                                }
                            })
                    }
                };
                blanks += usize::from(empty);
            }
            offset += fields.custom_type_groups[i] + usize::from(spec.has_alignment_capture());
        }
        blanks
    }

    pub fn parse_shorter(
        &self,
        parser: &FormatParser,
        string: &str,
        case_sensitive: bool,
        extra_types: Option<&HashMap<String, Py<PyAny>>>,
        evaluate: bool,
    ) -> PyResult<Option<Py<PyAny>>> {
        Python::attach(|py| {
            let mut attempts = 1;
            let n = self.names.len();
            for count in (0..n).rev() {
                let mut keep: Vec<_> = (0..count).collect();
                let mut pending = Vec::new();
                loop {
                    if attempts == MAX_LAYOUTS {
                        return Err(OptionalFieldLimitError::new_err(format!(
                            "Optional field search exceeded {MAX_LAYOUTS} layouts"
                        )));
                    }
                    attempts += 1;
                    let candidate =
                        self.candidate(py, attempts - 2, &parser.pattern, &keep, extra_types)?;
                    if let Some(matched) = candidate.capture_layout(string, case_sensitive)? {
                        let blanks = self.blank_required(&candidate, &matched, string.len());
                        if blanks == 0 || count == 0 {
                            if let Some(obj) = candidate.evaluate_layout(
                                parser,
                                string,
                                matched,
                                extra_types,
                                evaluate,
                            )? {
                                return Ok(Some(obj));
                            }
                        } else {
                            pending.push((blanks, candidate, matched));
                        }
                    }
                    // Next lexicographic combination, without enumerating a powerset.
                    let Some(i) = (0..count).rev().find(|&i| keep[i] < n - count + i) else {
                        break;
                    };
                    keep[i] += 1;
                    for j in i + 1..count {
                        keep[j] = keep[j - 1] + 1;
                    }
                }
                // Keep earlier fields first on ties. A repeated-name mismatch
                // can rule out the best candidate, while conversion errors propagate.
                pending.sort_by_key(|(blanks, _, _)| *blanks);
                for (_, candidate, matched) in pending {
                    if let Some(obj) =
                        candidate.evaluate_layout(parser, string, matched, extra_types, evaluate)?
                    {
                        return Ok(Some(obj));
                    }
                }
            }
            Ok(None)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pattern_cache::get_or_create_parser;

    #[test]
    fn shorter_layouts_survive_shared_cache_eviction() {
        Python::initialize();
        Python::attach(|py| {
            let parser = FormatParser::new("{name}, {city?}").unwrap();
            let optional = parser.optional.as_ref().unwrap();
            let layout = || {
                optional
                    .candidate(py, 0, &parser.pattern, &[], None)
                    .unwrap()
            };
            let first = Arc::downgrade(&layout());
            for i in 0..1001 {
                get_or_create_parser(&format!("eviction {i}"), None).unwrap();
            }
            let first = first.upgrade().expect("layout was evicted");
            assert!(Arc::ptr_eq(&first, &layout()));
        });
    }
}
