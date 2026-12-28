use crate::parser::matching::{match_layout, LayoutMatch, RegexMatchContext};
use crate::pattern_cache::{extract_extra_types_identity, ExtraTypeIdentity};
use crate::result::ParseResult;
use fancy_regex::Regex;
use formatparse_core::parser::pattern::ComposedPattern;
use formatparse_core::parser::MAX_FIELDS;
use formatparse_core::{FieldSpec, FieldType};
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use std::collections::HashMap;
use std::sync::Arc;

/// Field layout produced at pattern-compile time (narrow interface for matchers).
#[derive(Default)]
pub(crate) struct CompiledFields {
    /// Field index to span key for nested patterns and composed parsers.
    pub child_keys: HashMap<usize, String>,
    pub field_specs: Vec<FieldSpec>,
    pub field_names: Vec<Option<String>>,
    pub normalized_names: Vec<Option<String>>,
    /// Outer regex capture for each field, including unnamed fields.
    pub capture_indices: Vec<usize>,
    pub has_nested_dict_fields: Vec<bool>,
    pub nested_parsers: Vec<Option<Arc<FormatParser>>>,
    pub field_count: usize,
}

#[pyclass(module = "_formatparse", from_py_object)]
/// Compiled format pattern for parsing strings.
///
/// Construct with :func:`formatparse.compile` (or ``FormatParser(pattern, extra_types=...)`` in Python).
///
/// **Custom types:** converters passed as ``extra_types`` at compile time are stored
/// and merged with any ``extra_types`` passed per call to ``parse`` or ``search``
/// (per-call keys override stored keys).
///
/// **Pickling:** Only the pattern string is serialized. If the parser was built
/// with ``extra_types``, those converters are **not** restored after unpickling;
/// call ``compile(pattern, extra_types=...)`` again with the same mapping.
pub struct FormatParser {
    #[pyo3(get)]
    // Note: This field is actually used in __getstate__, format getter, and accessed from Python.
    // The dead_code warning is a false positive - the compiler doesn't recognize PyO3 getter usage.
    pub pattern: String,
    pub(crate) optional: Option<Arc<super::optional::OptionalFields>>,
    pub(crate) source: Arc<ComposedPattern>,
    // Cloning a Regex creates a fresh search cache. Share the warmed engines
    // across parsers returned by repeated compile() calls.
    pub(crate) regex: Arc<Regex>,
    pub(crate) capture_remainder: bool,
    pub(crate) regex_str: String, // Store the regex string for _expression property
    pub(crate) regex_case_insensitive: Option<Arc<Regex>>,
    pub(crate) search_regex: Arc<Regex>,
    pub(crate) search_regex_case_insensitive: Option<Arc<Regex>>,
    pub(crate) fields: Arc<CompiledFields>,
    #[allow(dead_code)]
    pub(crate) name_mapping: std::collections::HashMap<String, String>, // Map normalized -> original
    pub(crate) stored_extra_types: Option<HashMap<String, Py<PyAny>>>, // Store extra_types for use during conversion
    pub(crate) allows_empty_default_string_match: bool, // True iff parse("") can use empty-field fast path (issue #16)
}

impl FormatParser {
    /// Returns true when this parser matches a cache lookup: same normalized pattern and
    /// the same `extra_types` fingerprint as [`extract_extra_types_identity`].
    /// Used after an LRU hit on the hash key to rule out collisions.
    pub(crate) fn matches_pattern_cache_request(
        &self,
        py: Python<'_>,
        normalized_pattern: &str,
        identity: &[ExtraTypeIdentity],
    ) -> bool {
        if self.pattern != normalized_pattern {
            return false;
        }
        identity == extract_extra_types_identity(py, &self.stored_extra_types, Some(&self.source))
    }

    pub(crate) fn converter_pattern(
        converter: &Bound<'_, PyAny>,
    ) -> Option<(String, Option<Arc<ComposedPattern>>)> {
        let pattern = converter.getattr("pattern").ok()?;
        let regex = pattern.extract::<String>().ok()?;
        let source = converter
            .getattr("_formatparse_composed_parser")
            .or_else(|_| pattern.getattr("_formatparse_composed_parser"))
            .ok()
            .and_then(|parser| {
                let child = parser.extract::<PyRef<'_, Self>>().ok()?;
                (child.regex_str == regex).then(|| Arc::clone(&child.source))
            });
        Some((regex, source))
    }

    pub fn new(pattern: &str) -> PyResult<Self> {
        Self::new_with_extra_types(pattern, None)
    }

    pub fn new_with_extra_types(
        pattern: &str,
        extra_types: Option<HashMap<String, Py<PyAny>>>,
    ) -> PyResult<Self> {
        let pattern_owned = crate::pattern_normalize::prepare_compiled_pattern(pattern)?;
        Self::from_normalized_pattern(pattern_owned, extra_types)
    }

    /// Compile a validated pattern whose line continuations have already been folded.
    pub(crate) fn from_normalized_pattern(
        pattern_owned: String,
        extra_types: Option<HashMap<String, Py<PyAny>>>,
    ) -> PyResult<Self> {
        let source = Python::attach(|py| {
            let mut source = ComposedPattern {
                format: pattern_owned,
                ..ComposedPattern::default()
            };
            if let Some(ref extra_types_map) = extra_types {
                for (name, converter_obj) in extra_types_map {
                    if let Some((pattern, child)) = Self::converter_pattern(converter_obj.bind(py))
                    {
                        if let Some(child) = child {
                            source.composed_types.insert(name.clone(), child);
                        }
                        source.custom_patterns.insert(name.clone(), pattern);
                    }
                }
            }
            Arc::new(source)
        });

        Self::from_source(source, extra_types)
    }

    /// Derive layouts from the already validated regex fragments. Evaluation
    /// overrides supply values only, even when a layout is first tried later.
    pub(super) fn shorter_layout(&self, pattern: String) -> PyResult<Self> {
        Self::from_source(Self::source_for_pattern(&self.source, pattern), None)
    }

    fn source_for_pattern(source: &ComposedPattern, format: String) -> Arc<ComposedPattern> {
        Arc::new(ComposedPattern {
            format,
            custom_patterns: source.custom_patterns.clone(),
            composed_types: source.composed_types.clone(),
        })
    }

    fn from_source(
        source: Arc<ComposedPattern>,
        extra_types: Option<HashMap<String, Py<PyAny>>>,
    ) -> PyResult<Self> {
        let (
            mut regex_str_with_anchors,
            regex_str,
            field_specs,
            field_names,
            normalized_names,
            name_mapping,
            allows_empty_default_string_match,
        ) = source
            .compile(true)
            .map_err(crate::parser::pattern::pattern_compile_error_to_py)?;

        // Search/findall use a separate compile path without "empty delimited" `.*?` groups so
        // unanchored matching does not stop early (e.g. `{}, {}` on "Hello, World").
        let (regex_str_search_anchored, ..) = source
            .compile(false)
            .map_err(crate::parser::pattern::pattern_compile_error_to_py)?;

        // Validate field count
        if field_specs.len() > MAX_FIELDS {
            return Err(PyValueError::new_err(format!(
                "Pattern contains {} fields, which exceeds the maximum allowed count of {}",
                field_specs.len(),
                MAX_FIELDS
            )));
        }

        let nested_parsers: Vec<Option<Arc<FormatParser>>> = Python::attach(|py| -> PyResult<_> {
            let mut out = Vec::with_capacity(field_specs.len());
            for spec in &field_specs {
                if matches!(spec.field_type, FieldType::Nested) {
                    let sub = spec.nested_subpattern.as_ref().ok_or_else(|| {
                        PyValueError::new_err("internal error: nested field missing subpattern")
                    })?;
                    let cloned_et = extra_types.as_ref().map(|m| {
                        m.iter()
                            .map(|(k, v)| (k.clone(), v.clone_ref(py)))
                            .collect::<HashMap<_, _>>()
                    });
                    out.push(Some(Arc::new(Self::from_source(
                        Self::source_for_pattern(&source, sub.clone()),
                        cloned_et,
                    )?)));
                } else {
                    out.push(None);
                }
            }
            Ok(out)
        })?;
        // Derived layouts have no converter objects. Their capture offsets
        // come from the original fragments or a context-specific compiled body.
        let custom_type_groups = Python::attach(|py| -> PyResult<Vec<usize>> {
            field_specs
                .iter()
                .map(|spec| {
                    if let Some(converters) = &extra_types {
                        return crate::parser::matching::validate_custom_type_pattern(
                            spec, converters, py,
                        );
                    }
                    Ok(spec
                        .compiled_capture_count()
                        .unwrap_or_else(|| match &spec.field_type {
                            FieldType::Custom(name) => source
                                .custom_patterns
                                .get(name)
                                .map_or(0, |regex| formatparse_core::count_capturing_groups(regex)),
                            _ => 0,
                        }))
                })
                .collect()
        })?;

        // A nested or composed pattern can reuse a name from its parent.
        // Regex name lookup would then select the last group of that name.
        // Count each field wrapper and its inner groups once, at compile time.
        let mut capture_indices = Vec::with_capacity(field_specs.len());
        let mut next = 1usize;
        for (spec, groups) in field_specs.iter().zip(custom_type_groups) {
            capture_indices.push(next);
            next = next
                .checked_add(groups)
                .and_then(|n| n.checked_add(1 + usize::from(spec.has_alignment_capture())))
                .ok_or_else(|| PyValueError::new_err("Invalid regex capture count"))?;
        }

        // Pre-compute which fields have nested dict names (contain '[')
        // This avoids checking original_name.contains('[') in the hot path
        let has_nested_dict_fields: Vec<bool> = field_names
            .iter()
            .map(|name_opt| name_opt.as_ref().map(|n| n.contains('[')).unwrap_or(false))
            .collect();

        // A final DOTALL .*? followed by $ always takes the entire remainder.
        // Keep its empty group as a start marker so the prefix still determines
        // delimiter choice, whitespace consumption and capture numbering. Leave
        // regex_str intact for composition and use the original search pattern.
        let capture_remainder = field_specs.last().is_some_and(|spec| {
            if !spec.is_default_unconstrained_string() || spec.regex_lookahead.is_some() {
                return false;
            }
            match normalized_names.last().and_then(Option::as_deref) {
                Some(name) => regex_str_with_anchors.ends_with(&format!("(?P<{name}>.*?)$")),
                None => regex_str_with_anchors.ends_with("(.*?)$"),
            }
        });
        if capture_remainder {
            regex_str_with_anchors.truncate(regex_str_with_anchors.len() - ".*?)$".len());
            regex_str_with_anchors.push(')');
        }

        // Build regex with DOTALL flag
        let regex = formatparse_core::build_regex(&regex_str_with_anchors)
            .map_err(crate::error::core_error_to_py_err)?;

        let regex_search_anchored = formatparse_core::build_regex(&regex_str_search_anchored)
            .map_err(crate::error::core_error_to_py_err)?;

        // Build case-insensitive regex
        let regex_case_insensitive =
            formatparse_core::build_case_insensitive_regex(&regex_str_with_anchors);

        // Pre-compile search regex variants (without anchors)
        let search_regex =
            formatparse_core::build_search_regex(regex_search_anchored.as_str(), true)
                .map_err(crate::error::core_error_to_py_err)?;
        let search_regex_case_insensitive =
            formatparse_core::build_search_regex(regex_search_anchored.as_str(), false).ok();

        // Only parser-backed captures can supply child spans. Other custom
        // converters may return arbitrary results unrelated to this input.
        let mut child_keys = HashMap::new();
        let mut position = 0usize;
        for (i, (spec, name)) in field_specs.iter().zip(&field_names).enumerate() {
            if matches!(spec.field_type, FieldType::Nested)
                || matches!(&spec.field_type, FieldType::Custom(t) if source.composed_types.contains_key(t))
            {
                child_keys.insert(i, name.clone().unwrap_or_else(|| position.to_string()));
            }
            position += usize::from(name.is_none());
        }
        let field_count = field_specs.len();
        Ok(Self {
            optional: super::optional::OptionalFields::compile(&source.format)?.map(Arc::new),
            pattern: source.format.clone(),
            source,
            regex: Arc::new(regex),
            regex_str,
            capture_remainder,
            regex_case_insensitive: regex_case_insensitive.map(Arc::new),
            search_regex: Arc::new(search_regex),
            search_regex_case_insensitive: search_regex_case_insensitive.map(Arc::new),
            fields: Arc::new(CompiledFields {
                child_keys,
                field_specs,
                field_names,
                normalized_names,
                capture_indices,
                has_nested_dict_fields,
                nested_parsers,
                field_count,
            }),
            name_mapping,
            stored_extra_types: extra_types,
            allows_empty_default_string_match,
        })
    }

    pub fn search_pattern(
        &self,
        string: &str,
        case_sensitive: bool,
        extra_types: Option<HashMap<String, Py<PyAny>>>,
        evaluate_result: bool,
    ) -> PyResult<Option<Py<PyAny>>> {
        // Use pre-compiled search regex
        let search_regex = if case_sensitive {
            &self.search_regex
        } else {
            self.search_regex_case_insensitive
                .as_ref()
                .unwrap_or(&self.search_regex)
        };

        Python::attach(|py| {
            if let Some(captures) = search_regex
                .captures(string)
                .map_err(crate::error::fancy_regex_match_error)?
            {
                let extra_types_ref = if let Some(ref et) = extra_types {
                    et
                } else {
                    &HashMap::new()
                };
                return match_layout(
                    LayoutMatch::Regex(captures),
                    &RegexMatchContext {
                        optional: None,
                        case_sensitive,
                        string,
                        capture_remainder: false,
                        original: self,
                        fields: &self.fields,
                        py,
                        custom_converters: extra_types_ref,
                        evaluate_result,
                    },
                );
            }
            Ok(None)
        })
    }

    pub(crate) fn parse_internal(
        &self,
        string: &str,
        case_sensitive: bool,
        extra_types: Option<&HashMap<String, Py<PyAny>>>,
        evaluate_result: bool,
    ) -> PyResult<Option<Py<PyAny>>> {
        if let Some(matched) = self.capture_layout(string, case_sensitive)? {
            if let Some(result) = self.evaluate_layout(
                self,
                string,
                matched,
                case_sensitive,
                extra_types,
                evaluate_result,
            )? {
                return Ok(Some(result));
            }
        }
        if let Some(optional) = &self.optional {
            return optional.parse_shorter(
                self,
                string,
                case_sensitive,
                extra_types,
                evaluate_result,
            );
        }
        Ok(None)
    }

    pub(super) fn capture_layout<'t>(
        &self,
        string: &'t str,
        case_sensitive: bool,
    ) -> PyResult<Option<LayoutMatch<'t>>> {
        if string.is_empty()
            && self.allows_empty_default_string_match
            && self.fields.field_count > 0
        {
            return Ok(Some(LayoutMatch::EmptyDefaultStrings));
        }
        let regex = if case_sensitive {
            &self.regex
        } else {
            self.regex_case_insensitive.as_ref().unwrap_or(&self.regex)
        };
        Ok(regex
            .captures(string)
            .map_err(crate::error::fancy_regex_match_error)?
            .map(LayoutMatch::Regex))
    }

    pub(super) fn evaluate_layout(
        &self,
        original: &FormatParser,
        string: &str,
        matched: LayoutMatch<'_>,
        case_sensitive: bool,
        extra_types: Option<&HashMap<String, Py<PyAny>>>,
        evaluate_result: bool,
    ) -> PyResult<Option<Py<PyAny>>> {
        Python::attach(|py| {
            match_layout(
                matched,
                &RegexMatchContext {
                    string,
                    capture_remainder: self.capture_remainder,
                    case_sensitive,
                    original,
                    optional: original.optional.as_deref(),
                    fields: &self.fields,
                    py,
                    custom_converters: extra_types.unwrap_or(&HashMap::new()),
                    evaluate_result,
                },
            )
        })
    }

    /// Get the search regex for a given case sensitivity
    pub(crate) fn get_search_regex(&self, case_sensitive: bool) -> &Regex {
        if case_sensitive {
            &self.search_regex
        } else {
            self.search_regex_case_insensitive
                .as_ref()
                .unwrap_or(&self.search_regex)
        }
    }

    /// Parse one capture slice with this parser's pattern (nested fields, issue #12).
    pub(crate) fn parse_nested_capture(
        &self,
        py: Python<'_>,
        slice: &str,
        custom_converters: &HashMap<String, Py<PyAny>>,
    ) -> PyResult<Option<Py<ParseResult>>> {
        let mut merged = HashMap::new();
        if let Some(ref stored) = self.stored_extra_types {
            for (k, v) in stored {
                merged.insert(k.clone(), v.clone_ref(py));
            }
        }
        for (k, v) in custom_converters {
            merged.insert(k.clone(), v.clone_ref(py));
        }
        let opt = self.parse_internal(slice, true, Some(&merged), true)?;
        let Some(obj) = opt else {
            return Ok(None);
        };
        let bound = obj.bind(py);
        crate::result::normalize_python_result_spans(bound, slice)?;
        let pr = bound.cast::<ParseResult>().map_err(|_| {
            PyValueError::new_err("internal error: nested parse did not return ParseResult")
        })?;
        Ok(Some(pr.clone().unbind()))
    }
}

impl Clone for FormatParser {
    fn clone(&self) -> Self {
        Python::attach(|py| Self {
            optional: self.optional.clone(),
            pattern: self.pattern.clone(),
            source: Arc::clone(&self.source),
            regex: Arc::clone(&self.regex),
            capture_remainder: self.capture_remainder,
            regex_str: self.regex_str.clone(),
            regex_case_insensitive: self.regex_case_insensitive.clone(),
            search_regex: Arc::clone(&self.search_regex),
            search_regex_case_insensitive: self.search_regex_case_insensitive.clone(),
            fields: Arc::clone(&self.fields),
            name_mapping: self.name_mapping.clone(),
            stored_extra_types: self.stored_extra_types.as_ref().map(|m| {
                m.iter()
                    .map(|(k, v)| (k.clone(), v.clone_ref(py)))
                    .collect()
            }),
            allows_empty_default_string_match: self.allows_empty_default_string_match,
        })
    }
}
