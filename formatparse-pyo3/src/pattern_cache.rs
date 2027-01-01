//! LRU cache for compiled [`FormatParser`](crate::parser::FormatParser) instances.

use crate::parser::format_parser::Converters;
use crate::parser::matching::GroupCount;
use crate::parser::FormatParser;
use crate::pattern_normalize;
use formatparse_core::parser::pattern::ComposedPattern;
use hashlink::LruCache;
use once_cell::sync::Lazy;
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyFunction, PyString};
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, HashMap};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock};

struct CachedParser {
    time_locale: Option<String>,
    time_zones: Option<(String, String)>,
    parser: Arc<FormatParser>,
}

static PATTERN_CACHE: Lazy<Mutex<LruCache<u64, CachedParser>>> =
    Lazy::new(|| Mutex::new(LruCache::new(1000)));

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

struct ConverterMetadata {
    pattern: Option<String>,
    child: Option<Arc<ComposedPattern>>,
    count: GroupCount,
}

impl ConverterMetadata {
    fn read<'py>(converter: &Bound<'py, PyAny>) -> Self {
        let py = converter.py();
        // Exact Python functions store all three attributes in their dict.
        // Read it afresh, without raising AttributeError for missing keys.
        // Other callables may use descriptors, so keep normal lookup there.
        let attrs = if converter.is_exact_instance_of::<PyFunction>() {
            converter
                .getattr(pyo3::intern!(py, "__dict__"))
                .ok()
                .and_then(|v| v.cast_into::<PyDict>().ok())
        } else {
            None
        };
        let get = |key: &Bound<'py, PyString>| match &attrs {
            Some(dict) => dict.get_item(key).ok().flatten(),
            None => converter.getattr_opt(key).ok().flatten(),
        };
        Self::from_attributes(py, get(pyo3::intern!(py, "pattern")), get)
    }

    fn from_attributes<'py>(
        py: Python<'py>,
        pattern: Option<Bound<'py, PyAny>>,
        get: impl Fn(&Bound<'py, PyString>) -> Option<Bound<'py, PyAny>>,
    ) -> Self {
        let (pattern, child) = match Self::converter_pattern(py, pattern, &get) {
            Some((pattern, child)) => (Some(pattern), child),
            None => (None, None),
        };
        let count = GroupCount::from_value(get(pyo3::intern!(py, "regex_group_count")));
        Self {
            pattern,
            child,
            count,
        }
    }

    fn converter_pattern<'py>(
        py: Python<'py>,
        pattern: Option<Bound<'py, PyAny>>,
        get: impl Fn(&Bound<'py, PyString>) -> Option<Bound<'py, PyAny>>,
    ) -> Option<(String, Option<Arc<ComposedPattern>>)> {
        let pattern = pattern?;
        let regex = pattern.extract::<String>().ok()?;
        let key = pyo3::intern!(py, "_formatparse_composed_parser");
        // Only a str subclass such as regex_subpattern can carry a parser.
        let source = get(key)
            .or_else(|| {
                if pattern.is_exact_instance_of::<PyString>() {
                    return None;
                }
                pattern.getattr_opt(key).ok().flatten()
            })
            .and_then(|parser| Self::composed_source(parser, &regex));
        Some((regex, source))
    }

    fn composed_source(parser: Bound<'_, PyAny>, regex: &str) -> Option<Arc<ComposedPattern>> {
        let child = parser.extract::<PyRef<'_, FormatParser>>().ok()?;
        (child.regex_str == regex).then(|| Arc::clone(&child.source))
    }

    fn matches(&self, name: &str, parser: &FormatParser) -> bool {
        parser.group_counts.get(name) == Some(&self.count)
            && parser.source.custom_patterns.get(name) == self.pattern.as_ref()
            && parser.source.composed_types.get(name).map(Arc::as_ptr)
                == self.child.as_ref().map(Arc::as_ptr)
    }
}

/// A parser bound to one ordinary Python function can compare its live
/// pattern directly in Python, avoiding UTF-8 conversion and map lookups.
pub(crate) struct FunctionPattern {
    // A function can acquire its first pattern after compilation.
    pattern: Option<Py<PyString>>,
    count: GroupCount,
    // Deleting the pattern always selects the same default layout. Build
    // it on demand without evicting a previously matched replacement.
    fallback: OnceLock<Arc<FormatParser>>,
    replacement: Mutex<Option<Replacement>>,
}

// Retain at most one replacement per binding. The shared parser owns only
// regex metadata, so this cannot retain another caller's converter.
struct Replacement {
    pattern: Py<PyString>,
    count: GroupCount,
    parser: Arc<FormatParser>,
}

impl FunctionPattern {
    pub(crate) fn new(parser: &FormatParser, types: &Converters) -> Option<Self> {
        if types.len() != 1
            || !parser.source.composed_types.is_empty()
            || uses_time_locale(&parser.pattern)
        {
            return None;
        }
        let (name, converter) = types.iter().next()?;
        let fragment = parser.source.custom_patterns.get(name);
        Python::attach(|py| {
            converter
                .bind(py)
                .is_exact_instance_of::<PyFunction>()
                .then(|| Self {
                    pattern: fragment.map(|s| PyString::new(py, s).unbind()),
                    count: parser.group_counts[name],
                    fallback: OnceLock::new(),
                    replacement: Mutex::new(None),
                })
        })
    }

    #[inline]
    fn attributes<'py>(
        py: Python<'py>,
        types: &'py Converters,
    ) -> PyResult<(&'py str, Bound<'py, PyDict>)> {
        // The entire function dictionary can be replaced between rows.
        let (name, converter) = types.iter().next().expect("bound function");
        let dict = converter
            .bind(py)
            .getattr(pyo3::intern!(py, "__dict__"))?
            .cast_into::<PyDict>()?;
        Ok((name, dict))
    }

    #[inline(always)]
    pub(crate) fn validate_miss(
        &self,
        py: Python<'_>,
        parser: &FormatParser,
        types: &Converters,
    ) -> PyResult<()> {
        let (name, dict) = Self::attributes(py, types)?;
        if self.pattern.is_none() || self.fallback.get().is_some() {
            // A lone group count leaves no room for a pattern. Preserve
            // __index__ callbacks when the count is not an ordinary int.
            match dict.len() {
                0 => return Ok(()),
                1 => {
                    if let Ok(Some(declared)) =
                        dict.get_item(pyo3::intern!(py, "regex_group_count"))
                    {
                        if !declared.is_exact_instance_of::<pyo3::types::PyInt>() {
                            GroupCount::from_value(Some(declared));
                        }
                        return Ok(());
                    }
                }
                _ => {}
            }
        }
        self.refresh_dict(parser, name, &dict).map(drop)
    }

    pub(crate) fn refresh(
        &self,
        py: Python<'_>,
        parser: &FormatParser,
        types: &Converters,
    ) -> PyResult<Option<Arc<FormatParser>>> {
        let (name, dict) = Self::attributes(py, types)?;
        self.refresh_dict(parser, name, &dict)
    }

    fn refresh_dict<'py>(
        &self,
        parser: &FormatParser,
        name: &str,
        dict: &Bound<'py, PyDict>,
    ) -> PyResult<Option<Arc<FormatParser>>> {
        let py = dict.py();
        let get = |key: &Bound<'py, PyString>| dict.get_item(key).ok().flatten();
        let size = dict.len();
        let pattern = (size != 0)
            .then(|| get(pyo3::intern!(py, "pattern")))
            .flatten();
        let Some(pattern) = pattern else {
            // Group counts cannot affect the default layout, but reading
            // them can invoke Python's __index__ even on a miss.
            let count = if size == 0 {
                GroupCount::Missing
            } else {
                GroupCount::from_value(get(pyo3::intern!(py, "regex_group_count")))
            };
            if self.pattern.is_none() {
                return Ok(None);
            }
            if let Some(fallback) = self.fallback.get() {
                return Ok(Some(Arc::clone(fallback)));
            }
            let metadata = ConverterMetadata {
                pattern: None,
                child: None,
                count,
            };
            let fallback = Self::resolve(py, parser, name, metadata)?;
            let _ = self.fallback.set(Arc::clone(&fallback));
            return Ok(Some(fallback));
        };
        // A str subclass may override equality or carry a composed parser.
        let Ok(pat) = pattern.cast_exact::<PyString>() else {
            let metadata = ConverterMetadata::from_attributes(py, Some(pattern), get);
            if metadata.matches(name, parser) {
                return Ok(None);
            }
            return Self::resolve(py, parser, name, metadata).map(Some);
        };
        // With @with_pattern the only other attribute is often the
        // group count. Check for a composed parser only if a key remains.
        let declared = (size > 1)
            .then(|| get(pyo3::intern!(py, "regex_group_count")))
            .flatten();
        if size > 1 + usize::from(declared.is_some()) {
            if let Some(obj) = get(pyo3::intern!(py, "_formatparse_composed_parser")) {
                let pattern = pat.extract::<String>().ok();
                let metadata = ConverterMetadata {
                    child: pattern
                        .as_deref()
                        .and_then(|s| ConverterMetadata::composed_source(obj, s)),
                    pattern,
                    count: GroupCount::from_value(declared),
                };
                return Self::resolve(py, parser, name, metadata).map(Some);
            }
        }
        let count = GroupCount::from_value(declared);
        if let Some(original) = &self.pattern {
            if count == self.count && pat.as_any().eq(original.bind(py))? {
                return Ok(None);
            }
        }
        // Identity is sufficient for an immutable exact str. Never hold
        // this lock during Python callbacks, compilation or matching.
        {
            let slot = self.replacement.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(last) = slot.as_ref() {
                if count == last.count && pat.is(&last.pattern) {
                    return Ok(Some(Arc::clone(&last.parser)));
                }
            }
        }
        let metadata = ConverterMetadata {
            pattern: pat.extract::<String>().ok(),
            child: None,
            count,
        };
        let updated = Self::resolve(py, parser, name, metadata)?;
        let replacement = Replacement {
            pattern: pat.clone().unbind(),
            count,
            parser: Arc::clone(&updated),
        };
        let old = self
            .replacement
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .replace(replacement);
        drop(old);
        Ok(Some(updated))
    }

    fn resolve(
        py: Python<'_>,
        parser: &FormatParser,
        name: &str,
        metadata: ConverterMetadata,
    ) -> PyResult<Arc<FormatParser>> {
        let mut snapshot = ConverterSnapshot::default();
        snapshot.insert(name, metadata);
        lookup(py, &parser.pattern, snapshot)
    }
}

impl ConverterSnapshot {
    pub fn read(py: Python<'_>, converters: Option<&HashMap<String, Py<PyAny>>>) -> Self {
        let mut snapshot = Self::default();
        if let Some(converters) = converters {
            for (name, converter) in converters {
                snapshot.insert(name, ConverterMetadata::read(converter.bind(py)));
            }
        }
        snapshot
    }

    fn insert(&mut self, name: &str, metadata: ConverterMetadata) {
        if let Some(pattern) = metadata.pattern {
            self.source.custom_patterns.insert(name.to_owned(), pattern);
        }
        if let Some(child) = metadata.child {
            self.source.composed_types.insert(name.to_owned(), child);
        }
        self.group_counts.insert(name.to_owned(), metadata.count);
    }

    fn cache_key(
        &self,
        pattern: &str,
        time_locale: Option<&str>,
        time_zones: Option<&(String, String)>,
    ) -> u64 {
        let mut hasher = DefaultHasher::new();
        pattern.hash(&mut hasher);
        time_locale.hash(&mut hasher);
        time_zones.hash(&mut hasher);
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
            && *cached.parser.group_counts == self.group_counts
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
    pattern.contains('%')
        && ["%x", "%X", "%c", "%b", "%B", "%a", "%A", "%p", "%Z"]
            .iter()
            .any(|code| pattern.contains(code))
}

fn uses_time_zone(pattern: &str) -> bool {
    pattern.contains("%Z")
}

/// Get or create a FormatParser from cache
pub(crate) fn get_or_create_parser(
    pattern: &str,
    extra_types: Option<HashMap<String, Py<PyAny>>>,
) -> PyResult<Arc<FormatParser>> {
    let normalized = pattern_normalize::prepare_compiled_pattern(pattern)?;
    get_or_create_normalized_parser(&normalized, extra_types.as_ref())
}

/// Look up a validated pattern without folding literal backslash-newline pairs again.
pub(crate) fn get_or_create_normalized_parser(
    normalized: &str,
    extra_types: Option<&HashMap<String, Py<PyAny>>>,
) -> PyResult<Arc<FormatParser>> {
    Python::attach(|py| lookup(py, normalized, ConverterSnapshot::read(py, extra_types)))
}

/// Reuse the parser's own layout without building maps or locking the LRU
/// when the live converter metadata still matches the compiled fragments.
pub(crate) fn refresh_converters(
    parser: &FormatParser,
    converters: &HashMap<String, Py<PyAny>>,
) -> PyResult<Option<Arc<FormatParser>>> {
    if converters.len() != parser.group_counts.len() {
        return get_or_create_normalized_parser(&parser.pattern, Some(converters)).map(Some);
    }
    Python::attach(|py| {
        let entries = converters.iter();
        let mut live = entries.clone().enumerate();
        while let Some((index, (name, value))) = live.next() {
            let metadata = ConverterMetadata::read(value.bind(py));
            if metadata.matches(name, parser) {
                continue;
            }
            // A descriptor can change on each read. Copy the already checked
            // prefix from the compiled layout and read the remaining items once.
            let mut snapshot = ConverterSnapshot::default();
            for (key, _) in entries.take(index) {
                snapshot.insert(
                    key,
                    ConverterMetadata {
                        pattern: parser.source.custom_patterns.get(key).cloned(),
                        child: parser.source.composed_types.get(key).cloned(),
                        count: parser.group_counts[key],
                    },
                );
            }
            snapshot.insert(name, metadata);
            for (_, (key, converter)) in live {
                snapshot.insert(key, ConverterMetadata::read(converter.bind(py)));
            }
            return lookup(py, &parser.pattern, snapshot).map(Some);
        }
        Ok(None)
    })
}

fn lookup(
    py: Python<'_>,
    normalized: &str,
    mut snapshot: ConverterSnapshot,
) -> PyResult<Arc<FormatParser>> {
    // Locale composites, calendar names, and %Z timezone names are cached at
    // pattern or match time. Query LC_TIME / time.tzname only when needed.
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
    let time_zones = if uses_time_zone(normalized) {
        let time = py.import("time")?;
        Some(time.getattr("tzname")?.extract::<(String, String)>()?)
    } else {
        None
    };
    let key = snapshot.cache_key(normalized, time_locale.as_deref(), time_zones.as_ref());
    {
        let mut cache = lock_pattern_cache()?;
        if let Some(entry) = cache.get(&key) {
            if entry.time_locale == time_locale
                && entry.time_zones == time_zones
                && snapshot.matches(normalized, entry)
            {
                return Ok(Arc::clone(&entry.parser));
            }
        }
    }

    snapshot.source.format = normalized.to_owned();
    let parser = Arc::new(FormatParser::from_source(
        Arc::new(snapshot.source),
        Arc::new(snapshot.group_counts),
    )?);
    let entry = CachedParser {
        time_locale,
        time_zones,
        parser: Arc::clone(&parser),
    };
    lock_pattern_cache()?.insert(key, entry);
    Ok(parser)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_pattern_added_after_compile_survives_shared_cache_eviction() {
        Python::initialize();
        Python::attach(|py| {
            let converter = py.eval(c"lambda text: text", None, None).unwrap();
            let types = Converters::from([("Token".into(), converter.clone().unbind())]);
            let fmt = "{value:Token}";
            let parser = get_or_create_normalized_parser(fmt, Some(&types)).unwrap();
            let binding = FunctionPattern::new(&parser, &types).unwrap();
            let refresh = || binding.refresh(py, &parser, &types).unwrap();
            assert!(refresh().is_none());

            converter.setattr("pattern", "[a-z]+").unwrap();
            let first = refresh().unwrap();
            let key = ConverterSnapshot::read(py, Some(&types)).cache_key(fmt, None, None);
            lock_pattern_cache().unwrap().remove(&key);
            assert!(Arc::ptr_eq(&first, &refresh().unwrap()));

            converter.delattr("pattern").unwrap();
            assert!(refresh().is_none());
        });
    }

    #[test]
    fn deleted_pattern_reuses_default_layout_after_eviction_and_restoration() {
        Python::initialize();
        Python::attach(|py| {
            let converter = py.eval(c"lambda text: text", None, None).unwrap();
            converter.setattr("pattern", "[0-9]+").unwrap();
            let types = Converters::from([("Number".into(), converter.clone().unbind())]);
            let fmt = "{n:Number}";
            let parser = get_or_create_normalized_parser(fmt, Some(&types)).unwrap();
            let binding = FunctionPattern::new(&parser, &types).unwrap();
            let refresh = || binding.refresh(py, &parser, &types).unwrap();

            converter.delattr("pattern").unwrap();
            let fallback = refresh().unwrap();
            let key = ConverterSnapshot::read(py, Some(&types)).cache_key(fmt, None, None);
            lock_pattern_cache().unwrap().remove(&key);
            assert!(Arc::ptr_eq(&fallback, &refresh().unwrap()));

            converter.setattr("pattern", "[0-9]+").unwrap();
            assert!(refresh().is_none());
            converter.delattr("pattern").unwrap();
            assert!(Arc::ptr_eq(&fallback, &refresh().unwrap()));
        });
    }
}
