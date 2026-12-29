//! Ordered whole-string dispatch. A set match only nominates a parser.
use super::format_parser::Converters;
use super::format_parser_pymethods::validate_input;
use super::FormatParser;
use crate::pattern_cache::uses_time_locale;
use crate::ParseResult;
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyList, PyString};
use regex::RegexSet;

#[pyclass(name = "_MultiFormatParser", module = "_formatparse", frozen)]
pub struct MultiFormatParser {
    entries: Vec<FormatParser>,
    shared_converters: bool,
    sensitive: Option<RegexSet>,
    insensitive: Option<RegexSet>,
}

// An always-matching slot keeps fallback parsers at their original indices.
// Optional layouts may match a shorter regex. Locale and converter metadata
// can change after compilation, even during a previous candidate's conversion.
const FALLBACK: &str = r"\A";

fn candidate_set(entries: &[FormatParser], case_sensitive: bool) -> Option<RegexSet> {
    if entries.len() < 2 {
        return None;
    }
    let mut expressions: Vec<_> = entries
        .iter()
        .map(|parser| {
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

// Direct construction can supply different converters with identical regexes.
// Compare by identity without invoking Python equality or inspecting metadata.
fn share_converters(entries: &[FormatParser]) -> bool {
    let Some(first) = entries.first().and_then(|p| p.stored_extra_types.as_ref()) else {
        return false;
    };
    entries[1..].iter().all(|parser| {
        let Some(types) = &parser.stored_extra_types else {
            return false;
        };
        types.len() == first.len()
            && first
                .iter()
                .all(|(key, value)| types.get(key).is_some_and(|v| v.is(value)))
    })
}

#[pymethods]
impl MultiFormatParser {
    #[new]
    fn new(mut entries: Vec<FormatParser>, converters: &Bound<'_, PyDict>) -> PyResult<Self> {
        // Try the first parser directly. Later suffix patterns can require
        // scanning the entire record even when the first prefix already wins.
        let tail = entries.get(1..).unwrap_or_default();
        let sensitive = candidate_set(tail, true);
        let insensitive = candidate_set(tail, false);
        let shared_converters = share_converters(&entries);
        for (index, parser) in entries.iter_mut().enumerate() {
            if let Some(types) = parser.stored_extra_types.take() {
                if !shared_converters || index == 0 {
                    converters.set_item(index, types)?;
                }
            }
        }
        Ok(Self {
            entries,
            shared_converters,
            sensitive,
            insensitive,
        })
    }

    fn parse(
        &self,
        py: Python<'_>,
        string: &Bound<'_, PyString>,
        case_sensitive: bool,
        names: &Bound<'_, PyList>,
        converters: Option<&Bound<'_, PyDict>>,
    ) -> PyResult<Option<Py<ParseResult>>> {
        if self.entries.is_empty() {
            return Ok(None);
        }
        let text = string.to_cow()?;
        let string = text.as_ref();
        validate_input(string)?;
        // Extract shared bindings once per record. parse_validated still reads
        // live converter metadata for each candidate.
        let (shared, per_entry) = match converters {
            Some(maps) if self.shared_converters => (
                Some(maps.as_any().get_item(0)?.extract::<Converters>()?),
                None,
            ),
            _ => (None, converters),
        };
        let try_entry = |index: usize| -> PyResult<Option<Py<ParseResult>>> {
            let parser = &self.entries[index];
            let types = match per_entry {
                Some(maps) => maps.get_item(index)?.map(|m| m.extract()).transpose()?,
                None => None,
            };
            let Some(result) = parser.parse_validated(
                string,
                case_sensitive,
                shared.as_ref().or(types.as_ref()),
                true,
            )?
            else {
                return Ok(None);
            };
            let result = result.into_bound(py).cast_into::<ParseResult>()?;
            let name = names.as_any().get_item(index)?.cast_into::<PyString>()?;
            ParseResult::with_pattern_name(result, name).map(Some)
        };

        if let Some(result) = try_entry(0)? {
            return Ok(Some(result));
        }
        let set = if case_sensitive {
            &self.sensitive
        } else {
            &self.insensitive
        };
        // Empty default fields can succeed without a regex match.
        if let Some(set) = set.as_ref().filter(|_| !string.is_empty()) {
            for index in set.matches(string).iter() {
                if let Some(result) = try_entry(index + 1)? {
                    return Ok(Some(result));
                }
            }
        } else {
            for index in 1..self.entries.len() {
                if let Some(result) = try_entry(index)? {
                    return Ok(Some(result));
                }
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
            let entries = [
                "first",
                "A {id:d}",
                "{n:d(?!px)}",
                "B {id:d}",
                "{id:d}/{note?}",
            ]
            .into_iter()
            .map(|pattern| FormatParser::new(pattern).unwrap())
            .collect();
            let parser = MultiFormatParser::new(entries, &PyDict::new(py)).unwrap();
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
