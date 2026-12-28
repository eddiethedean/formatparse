//! Whole-string optional layouts. Only compile shorter patterns on demand, with
//! the same compiler as explicit alternatives.
use super::matching::{capture::extract_capture, LayoutMatch, RegexMatchContext};
use super::FormatParser;
use crate::types::builtin_convert::{convert_builtin_scalar, ConvertOutcome};
use crate::types::conversion::{converter_key, validate_alignment_precision_for_capture};
use formatparse_core::parser::pattern::{parse_field, parse_field_path};
use lru::LruCache;
use once_cell::sync::Lazy;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use std::collections::{HashMap, HashSet};
use std::num::NonZeroUsize;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

const MAX_LAYOUTS: usize = 64;

// Bound retained layouts across all parents, independently of the ordinary
// pattern LRU. Clones share the parent ID and its deterministic layout order.
const LAYOUT_CACHE_SIZE: usize = 256;
type LayoutCache = LruCache<(u64, usize), Arc<FormatParser>>;
static LAYOUTS: Lazy<Mutex<LayoutCache>> =
    Lazy::new(|| Mutex::new(LruCache::new(NonZeroUsize::new(LAYOUT_CACHE_SIZE).unwrap())));
static NEXT_PARENT_ID: AtomicU64 = AtomicU64::new(0);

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
    repeated: HashSet<String>,
    has_alignment_precision: bool,
    dictionary_roots: HashSet<String>,
    parent_id: u64,
}

impl OptionalFields {
    pub fn compile(pattern: &str) -> PyResult<Option<Self>> {
        if !pattern.contains("?}") {
            return Ok(None);
        }
        let mut fields = Vec::new();
        let mut names = HashSet::new();
        let mut required = HashSet::new();
        let mut repeated = HashSet::new();
        let mut has_alignment_precision = false;
        let mut dictionary_roots = HashSet::new();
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
            let (spec, name) =
                parse_field(&mut chars, 0).map_err(super::pattern::pattern_compile_error_to_py)?;
            has_alignment_precision |= spec.alignment.is_some() && spec.precision.is_some();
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
                    if name.contains('[') {
                        if let Some(root) = parse_field_path(&name).into_iter().next() {
                            dictionary_roots.insert(root);
                        }
                    }
                    if !required.insert(name.clone()) {
                        repeated.insert(name);
                    }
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
        dictionary_roots.retain(|root| names.contains(root));
        Ok((!names.is_empty()).then(|| Self {
            fields,
            names,
            repeated,
            has_alignment_precision,
            dictionary_roots,
            parent_id: NEXT_PARENT_ID.fetch_add(1, Ordering::Relaxed),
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
        let key = (self.parent_id, index);
        let lock = || LAYOUTS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(parser) = lock().get(&key).cloned() {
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
        // Release the mutex before dropping evicted parsers. A converter's
        // Python finalizer can re-enter parsing.
        let evicted = lock().push(key, Arc::clone(&parser));
        drop(evicted);
        Ok(parser)
    }

    pub(super) fn contains(&self, name: &Option<String>) -> bool {
        name.as_ref().is_some_and(|n| self.names.contains(n))
    }

    pub(super) fn has_repeated_names(&self) -> bool {
        !self.repeated.is_empty()
    }

    /// Reject invalid captures before any user converter runs or a deferred
    /// match commits to a layout. Include positional fields and inner groups.
    pub(super) fn accepts(
        &self,
        captures: &fancy_regex::Captures<'_, str>,
        ctx: &RegexMatchContext<'_>,
    ) -> PyResult<bool> {
        if !self.has_alignment_precision
            && self.repeated.is_empty()
            && self.dictionary_roots.is_empty()
        {
            return Ok(true);
        }
        let mut seen = HashMap::new();
        let mut conflict = None;
        let mut offset = 0;
        for (i, spec) in ctx.field_specs.iter().enumerate() {
            let group_offset = offset;
            offset += ctx.custom_type_groups[i] + usize::from(spec.has_alignment_capture());
            let checked_name = ctx.field_names[i].as_ref().filter(|name| {
                self.repeated.contains(*name) || self.dictionary_roots.contains(*name)
            });
            let check_alignment = spec.alignment.is_some() && spec.precision.is_some();
            if !check_alignment && checked_name.is_none() {
                continue;
            }
            let Some(cap) =
                extract_capture(captures, i, ctx.normalized_names, spec, i + 1, group_offset)
            else {
                continue;
            };
            let value = if ctx.capture_remainder && i + 1 == ctx.field_specs.len() {
                &ctx.string[cap.start()..]
            } else {
                cap.as_str()
            };
            if check_alignment && !validate_alignment_precision_for_capture(spec, value) {
                return Ok(false);
            }
            let Some(name) = checked_name else { continue };
            if self.dictionary_roots.contains(name) {
                if !value.is_empty() {
                    conflict = Some(name);
                }
                continue;
            }
            // A custom converter can make different strings equal. Leave it,
            // merged dates and conversion errors to the normal evaluation path.
            if ctx.custom_converters.contains_key(converter_key(spec)) {
                continue;
            }
            if let ConvertOutcome::Ok(scalar) = convert_builtin_scalar(spec, value) {
                let converted = scalar.to_py_object(ctx.py)?;
                if let Some(previous) = seen.insert(name, converted.clone_ref(ctx.py)) {
                    if !previous.bind(ctx.py).eq(converted.bind(ctx.py))? {
                        return Ok(false);
                    }
                }
            }
        }
        if let Some(name) = conflict {
            return Err(PyValueError::new_err(format!(
                "Populated optional field '{name}' conflicts with a required dictionary"
            )));
        }
        Ok(true)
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
                                case_sensitive,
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
                    if let Some(obj) = candidate.evaluate_layout(
                        parser,
                        string,
                        matched,
                        case_sensitive,
                        extra_types,
                        evaluate,
                    )? {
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
    fn shorter_layouts_survive_pattern_eviction_but_share_a_bounded_cache() {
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
            assert!(Arc::ptr_eq(
                &first.upgrade().expect("layout was evicted"),
                &layout()
            ));

            // Keep all parents alive so dropping them cannot mask unbounded
            // retention. Each miss visits all 63 shorter layouts.
            let mut parents = Vec::new();
            for i in 0..=LAYOUT_CACHE_SIZE / (MAX_LAYOUTS - 1) {
                let pattern = format!("{i}:") + "{id:d}|{a?}|{b?}|{c?}|{d?}|{e?}|{f?}";
                let parent = FormatParser::new(&pattern).unwrap();
                assert!(parent
                    .parse_internal("miss", true, None, true)
                    .unwrap()
                    .is_none());
                parents.push(parent);
            }
            assert!(first.upgrade().is_none(), "cold layout remained pinned");
            assert_eq!(layout().pattern, "{name}");
            assert!(parser
                .parse_internal("Ada", true, None, true)
                .unwrap()
                .is_some());
        });
    }
}
