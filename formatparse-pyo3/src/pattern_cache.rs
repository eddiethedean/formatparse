//! LRU cache for compiled [`FormatParser`](crate::parser::FormatParser) instances.

use crate::parser::FormatParser;
use crate::pattern_normalize;
use formatparse_core::parser::pattern::ComposedPattern;
use lru::LruCache;
use once_cell::sync::Lazy;
use pyo3::prelude::*;
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex};

static PATTERN_CACHE: Lazy<Mutex<LruCache<u64, Arc<FormatParser>>>> =
    Lazy::new(|| Mutex::new(LruCache::new(NonZeroUsize::new(1000).unwrap())));

fn lock_pattern_cache(
) -> Result<std::sync::MutexGuard<'static, LruCache<u64, Arc<FormatParser>>>, PyErr> {
    PATTERN_CACHE.lock().map_err(|_| {
        pyo3::exceptions::PyRuntimeError::new_err("formatparse pattern cache mutex was poisoned")
    })
}

#[derive(PartialEq, Eq, Hash)]
pub(crate) struct ExtraTypeIdentity {
    name: String,
    pattern: String,
    group_count: i64,
    composed_source_id: Option<usize>,
}

/// Sorted metadata that determines the compiled form of each converter.
/// On cache hits, read composition metadata from the source used at compilation.
pub(crate) fn extract_extra_types_identity(
    py: Python<'_>,
    extra_types: &Option<HashMap<String, Py<PyAny>>>,
    compiled_source: Option<&ComposedPattern>,
) -> Vec<ExtraTypeIdentity> {
    let mut out = Vec::new();
    if let Some(extra_types) = extra_types {
        for (name, converter_obj) in extra_types {
            let converter_ref = converter_obj.bind(py);
            let (pattern, composed_source_id) = match compiled_source {
                Some(source) => (
                    source
                        .custom_patterns
                        .get(name)
                        .cloned()
                        .unwrap_or_default(),
                    source
                        .composed_types
                        .get(name)
                        .map(|child| Arc::as_ptr(child) as usize),
                ),
                None => FormatParser::converter_pattern(converter_ref)
                    .map(|(pattern, child)| {
                        (
                            pattern,
                            child.as_ref().map(|child| Arc::as_ptr(child) as usize),
                        )
                    })
                    .unwrap_or_default(),
            };
            const GC_MISSING: i64 = -1;
            const GC_NONE: i64 = -2;
            let gc_tag = match converter_ref.getattr("regex_group_count") {
                Ok(v) => {
                    if v.is_none() {
                        GC_NONE
                    } else if let Ok(n) = v.extract::<i64>() {
                        n
                    } else {
                        GC_MISSING
                    }
                }
                Err(_) => GC_MISSING,
            };
            out.push(ExtraTypeIdentity {
                name: name.clone(),
                pattern,
                group_count: gc_tag,
                composed_source_id,
            });
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
    }
    out
}

/// Create a cache key hash from pattern and `extra_types`.
///
/// Composition depends on a child's format and converters even when its standalone
/// regex matches a plain converter's regex. Cached parsers retain the child source.
///
/// Callers must verify cache hits (see `FormatParser::matches_pattern_cache_request`)
/// because hash keys can theoretically collide.
fn create_cache_key_hash(pattern: &str, extra_types: &[ExtraTypeIdentity]) -> u64 {
    let mut hasher = DefaultHasher::new();
    pattern.hash(&mut hasher);
    extra_types.hash(&mut hasher);
    hasher.finish()
}

/// Get or create a FormatParser from cache
pub(crate) fn get_or_create_parser(
    pattern: &str,
    extra_types: Option<HashMap<String, Py<PyAny>>>,
) -> PyResult<Arc<FormatParser>> {
    let normalized = pattern_normalize::prepare_compiled_pattern(pattern)?;
    get_or_create_normalized_parser(&normalized, extra_types)
}

/// Look up a validated pattern without folding literal backslash-newline pairs again.
pub(crate) fn get_or_create_normalized_parser(
    normalized: &str,
    extra_types: Option<HashMap<String, Py<PyAny>>>,
) -> PyResult<Arc<FormatParser>> {
    Python::attach(|py| -> PyResult<Arc<FormatParser>> {
        let identity = extract_extra_types_identity(py, &extra_types, None);
        let cache_key = create_cache_key_hash(normalized, &identity);

        let cached = {
            let mut cache = lock_pattern_cache()?;
            cache.get(&cache_key).cloned()
        };

        if let Some(cached_parser) = cached {
            if cached_parser.matches_pattern_cache_request(py, normalized, &identity) {
                return Ok(cached_parser);
            }
            let warnings = py.import("warnings")?;
            let msg = "formatparse pattern cache: hash collision or stale entry (e.g. \
                       mutated converter.pattern on a cached extra_types dict); recompiling";
            warnings.call_method1("warn", (msg,))?;
        }

        let parser = Arc::new(FormatParser::from_normalized_pattern(
            normalized.to_owned(),
            extra_types,
        )?);

        {
            let mut cache = lock_pattern_cache()?;
            cache.put(cache_key, parser.clone());
        }

        Ok(parser)
    })
}
