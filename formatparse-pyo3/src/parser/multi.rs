//! Ordered whole-string dispatch. A set match only nominates a parser.
use super::format_parser_pymethods::validate_input;
use super::FormatParser;
use crate::pattern_cache::uses_time_locale;
use crate::ParseResult;
use pyo3::prelude::*;
use pyo3::types::PyString;
use regex::RegexSet;

type Entry = (Py<PyString>, FormatParser);

/// Compiled named formats in priority order. Build with ``formatparse.compile_many``.
#[pyclass(module = "_formatparse", frozen)]
pub struct MultiFormatParser {
    entries: Vec<Entry>,
    sensitive: Option<RegexSet>,
    insensitive: Option<RegexSet>,
}

// An always-matching slot keeps fallback parsers at their original indices.
// Optional layouts may match a shorter regex. Locale and converter metadata
// can change after compilation, even during a previous candidate's conversion.
const FALLBACK: &str = r"\A";

fn candidate_set(entries: &[Entry], case_sensitive: bool) -> Option<RegexSet> {
    if entries.len() < 2 {
        return None;
    }
    let mut expressions: Vec<_> = entries
        .iter()
        .map(|(_, parser)| {
            if parser.optional.is_some()
                || parser
                    .stored_extra_types
                    .as_ref()
                    .is_some_and(|m| !m.is_empty())
                || uses_time_locale(&parser.pattern)
            {
                FALLBACK
            } else {
                parser.full_regex(case_sensitive).as_str()
            }
        })
        .collect();
    if expressions.iter().all(|&expr| expr == FALLBACK) {
        return None;
    }
    match RegexSet::new(&expressions) {
        Ok(set) => Some(set),
        Err(regex::Error::Syntax(_)) => {
            // Only pay for per-expression checks if the set includes syntax
            // such as lookarounds that fancy-regex alone supports.
            for expr in &mut expressions {
                if regex::Regex::new(expr).is_err() {
                    *expr = FALLBACK;
                }
            }
            RegexSet::new(expressions).ok()
        }
        // A combined set can exceed the size limit despite valid members.
        Err(_) => None,
    }
}

#[pymethods]
impl MultiFormatParser {
    #[new]
    fn new(entries: Vec<Entry>) -> Self {
        Self {
            sensitive: candidate_set(&entries, true),
            insensitive: candidate_set(&entries, false),
            entries,
        }
    }

    /// Return the first successful ParseResult with its pattern_name, or None.
    /// A conversion error stops matching immediately.
    #[pyo3(signature = (string, case_sensitive=false))]
    fn parse(
        &self,
        py: Python<'_>,
        string: &str,
        case_sensitive: bool,
    ) -> PyResult<Option<Py<ParseResult>>> {
        validate_input(string)?;
        let set = if case_sensitive {
            &self.sensitive
        } else {
            &self.insensitive
        };
        // Empty default fields can succeed without a regex match.
        if let Some(set) = set.as_ref().filter(|_| !string.is_empty()) {
            let matches = set.matches(string);
            return self.try_candidates(py, string, case_sensitive, matches.iter());
        }
        self.try_candidates(py, string, case_sensitive, 0..self.entries.len())
    }
}

impl MultiFormatParser {
    fn try_candidates(
        &self,
        py: Python<'_>,
        string: &str,
        case_sensitive: bool,
        indices: impl Iterator<Item = usize>,
    ) -> PyResult<Option<Py<ParseResult>>> {
        for index in indices {
            let (name, parser) = &self.entries[index];
            if let Some(result) = parser.parse_validated(string, case_sensitive, None, true)? {
                let result = result.into_bound(py).cast_into::<ParseResult>()?.unbind();
                result.borrow_mut(py).pattern_name = Some(name.clone_ref(py));
                return Ok(Some(result));
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_filters_ordinary_formats_around_fallbacks() {
        Python::initialize();
        Python::attach(|py| {
            let entries = ["A {id:d}", "{n:d(?!px)}", "B {id:d}", "{id:d}/{note?}"]
                .into_iter()
                .map(|pattern| {
                    (
                        PyString::new(py, pattern).unbind(),
                        FormatParser::new(pattern).unwrap(),
                    )
                })
                .collect();
            let parser = MultiFormatParser::new(entries);
            let insensitive = parser.insensitive.unwrap();
            let sensitive = parser.sensitive.unwrap();
            assert_eq!(
                insensitive.matches("b 2").iter().collect::<Vec<_>>(),
                [1, 2, 3]
            );
            assert_eq!(sensitive.matches("b 2").iter().collect::<Vec<_>>(), [1, 3]);
        });
    }
}
