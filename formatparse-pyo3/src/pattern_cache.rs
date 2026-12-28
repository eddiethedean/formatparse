//! LRU cache for compiled [`FormatParser`](crate::parser::FormatParser) instances.

use crate::parser::matching::GroupCount;
use crate::parser::FormatParser;
use crate::pattern_normalize;
use formatparse_core::parser::pattern::ComposedPattern;
use lru::LruCache;
use once_cell::sync::Lazy;
use pyo3::prelude::*;
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, HashMap};
use std::hash::{Hash, Hasher};
use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex};

struct CachedParser {
    time_locale: Option<String>,
    parser: Arc<FormatParser>,
    group_counts: BTreeMap<String, GroupCount>,
}

static PATTERN_CACHE: Lazy<Mutex<LruCache<u64, CachedParser>>> =
    Lazy::new(|| Mutex::new(LruCache::new(NonZeroUsize::new(1000).unwrap())));

fn lock_pattern_cache() -> Result<std::sync::MutexGuard<'static, LruCache<u64, CachedParser>>, PyErr>
{
    PATTERN_CACHE.lock().map_err(|_| {
        pyo3::exceptions::PyRuntimeError::new_err("formatparse pattern cache mutex was poisoned")
    })
}

/// Read Python metadata once per lookup. Cache identity, validation and
/// compilation must all describe the same regex, even for property getters.
#[derive(Default)]
pub(crate) struct ConverterSnapshot {
    pub source: ComposedPattern,
    pub group_counts: BTreeMap<String, GroupCount>,
}

impl ConverterSnapshot {
    pub fn read(py: Python<'_>, converters: Option<&HashMap<String, Py<PyAny>>>) -> Self {
        let mut snapshot = Self::default();
        if let Some(converters) = converters {
            for (name, converter) in converters {
                let converter = converter.bind(py);
                if let Some((pattern, child)) = FormatParser::converter_pattern(converter) {
                    snapshot
                        .source
                        .custom_patterns
                        .insert(name.clone(), pattern);
                    if let Some(child) = child {
                        snapshot.source.composed_types.insert(name.clone(), child);
                    }
                }
                snapshot
                    .group_counts
                    .insert(name.clone(), GroupCount::read(converter));
            }
        }
        snapshot
    }

    fn cache_key(&self, pattern: &str, time_locale: Option<&str>) -> u64 {
        let mut hasher = DefaultHasher::new();
        pattern.hash(&mut hasher);
        time_locale.hash(&mut hasher);
        // The ordered map includes converters without a pattern, too.
        for (name, count) in &self.group_counts {
            name.hash(&mut hasher);
            count.hash(&mut hasher);
            self.source.custom_patterns.get(name).hash(&mut hasher);
            self.source
                .composed_types
                .get(name)
                .map(Arc::as_ptr)
                .hash(&mut hasher);
        }
        hasher.finish()
    }

    fn matches(&self, pattern: &str, cached: &CachedParser) -> bool {
        let source = &cached.parser.source;
        source.format == pattern
            && cached.group_counts == self.group_counts
            && source.custom_patterns == self.source.custom_patterns
            && source.composed_types.len() == self.source.composed_types.len()
            && self.source.composed_types.iter().all(|(name, child)| {
                source
                    .composed_types
                    .get(name)
                    .is_some_and(|other| Arc::ptr_eq(child, other))
            })
    }
}

pub(crate) fn uses_time_locale(pattern: &str) -> bool {
    pattern.contains('%') && ["%x", "%X", "%c"].iter().any(|code| pattern.contains(code))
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
        let mut snapshot = ConverterSnapshot::read(py, extra_types.as_ref());
        // Locale composites are expanded into concrete regexes at compile
        // time. Query LC_TIME only for formats which can depend on it.
        let time_locale = if uses_time_locale(normalized) {
            let locale = py.import("locale")?;
            Some(
                locale
                    .call_method1("setlocale", (locale.getattr("LC_TIME")?,))?
                    .extract::<String>()?,
            )
        } else {
            None
        };
        let key = snapshot.cache_key(normalized, time_locale.as_deref());
        {
            let mut cache = lock_pattern_cache()?;
            if let Some(entry) = cache.get(&key) {
                if entry.time_locale == time_locale && snapshot.matches(normalized, entry) {
                    return Ok(Arc::clone(&entry.parser));
                }
            }
        }

        snapshot.source.format = normalized.to_owned();
        let parser = Arc::new(FormatParser::from_source(
            Arc::new(snapshot.source),
            // Cache only regex metadata. Each caller supplies its own callables.
            None,
            Some(&snapshot.group_counts),
        )?);
        let entry = CachedParser {
            time_locale,
            parser: Arc::clone(&parser),
            group_counts: snapshot.group_counts,
        };
        lock_pattern_cache()?.put(key, entry);
        Ok(parser)
    })
}
