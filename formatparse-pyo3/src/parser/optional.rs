//! Whole-string optional layouts. Only compile shorter patterns on demand, through
//! the same bounded cache and compiler as explicit alternatives.
use super::FormatParser;
use crate::match_rs::Match;
use crate::pattern_cache::get_or_create_normalized_parser;
use crate::result::ParseResult;
use formatparse_core::parser::pattern::parse_field;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::{Arc, Mutex, Weak};

const MAX_LAYOUTS: usize = 64;

pyo3::create_exception!(
    _formatparse,
    OptionalFieldLimitError,
    pyo3::exceptions::PyRuntimeError
);

struct Field {
    range: Range<usize>,
    optional: bool,
}

pub(crate) struct OptionalFields {
    fields: Vec<Field>,
    names: HashSet<String>,
    // Layout order is input-independent. Weak references let the shared LRU
    // evict cold regexes without forcing hot parses to rebuild pattern strings.
    layouts: Mutex<Vec<Weak<FormatParser>>>,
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
        if let Some(parser) = lock().get(index).and_then(Weak::upgrade) {
            return Ok(parser);
        }
        let converters = extra_types.map(|m| {
            m.iter()
                .map(|(k, v)| (k.clone(), v.clone_ref(py)))
                .collect()
        });
        let parser = get_or_create_normalized_parser(&self.layout(pattern, keep), converters)?;
        let mut layouts = lock();
        if index >= layouts.len() {
            layouts.resize_with(index + 1, Weak::new);
        }
        layouts[index] = Arc::downgrade(&parser);
        Ok(parser)
    }

    // Count blank required captures before pruning only empty optional captures.
    fn finish(&self, obj: &Bound<'_, PyAny>, pattern: &str) -> PyResult<usize> {
        let blank_required = |spans: &HashMap<String, (usize, usize)>| {
            spans
                .iter()
                .filter(|(key, (a, b))| a == b && !self.names.contains(*key))
                .count()
        };
        if let Ok(result) = obj.cast::<ParseResult>() {
            let mut result = result.borrow_mut();
            let blanks = blank_required(&result.field_spans);
            for name in &self.names {
                if result.field_spans.get(name).is_some_and(|(a, b)| a == b) {
                    result.named.remove(name);
                    result.field_spans.remove(name);
                }
            }
            Ok(blanks)
        } else {
            let mut raw = obj.cast::<Match>()?.borrow_mut();
            let blanks = blank_required(&raw.field_spans);
            raw.omit_empty_optional(pattern, &self.names);
            Ok(blanks)
        }
    }

    pub fn parse(
        &self,
        parser: &FormatParser,
        string: &str,
        case_sensitive: bool,
        extra_types: Option<&HashMap<String, Py<PyAny>>>,
        evaluate: bool,
    ) -> PyResult<Option<Py<PyAny>>> {
        Python::attach(|py| {
            if let Some(obj) = parser.parse_layout(string, case_sensitive, extra_types, evaluate)? {
                self.finish(obj.bind(py), &parser.pattern)?;
                return Ok(Some(obj));
            }
            let mut attempts = 1;
            let n = self.names.len();
            for count in (0..n).rev() {
                let mut keep: Vec<_> = (0..count).collect();
                let mut best = None;
                let mut fewest_blanks = usize::MAX;
                loop {
                    if attempts == MAX_LAYOUTS {
                        return Err(OptionalFieldLimitError::new_err(format!(
                            "Optional field search exceeded {MAX_LAYOUTS} layouts"
                        )));
                    }
                    attempts += 1;
                    let candidate =
                        self.candidate(py, attempts - 2, &parser.pattern, &keep, extra_types)?;
                    if let Some(obj) =
                        candidate.parse_layout(string, case_sensitive, extra_types, evaluate)?
                    {
                        let blanks = self.finish(obj.bind(py), &parser.pattern)?;
                        // A trailing delimiter can otherwise assign "Ada" to title
                        // and leave name empty. Preserve the first tie at each score.
                        if blanks == 0 || count == 0 {
                            return Ok(Some(obj));
                        }
                        if blanks < fewest_blanks {
                            best = Some(obj);
                            fewest_blanks = blanks;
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
                if best.is_some() {
                    return Ok(best);
                }
            }
            Ok(None)
        })
    }
}
