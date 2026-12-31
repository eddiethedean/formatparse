use crate::error::regex_error;
use once_cell::sync::Lazy;
use pyo3::prelude::*;
use pyo3::IntoPyObjectExt;
use regex::Regex;
use std::collections::HashMap;

static GROUP_NAME: Lazy<Regex> = Lazy::new(|| Regex::new(r"\(\?P<(\w+)>").unwrap());

/// Share strptime's token boundaries between the outer scan and the
/// duplicate-directive fallback. Keep group names until we know which
/// components the caller needs to capture.
fn directive_patterns(format: &str, codes: &str) -> PyResult<HashMap<char, String>> {
    let mut patterns = HashMap::new();
    if !format.contains('%') {
        return Ok(patterns);
    }
    let mut chars = format.chars();
    while let Some(ch) = chars.next() {
        if ch == '%' {
            let Some(code) = chars.next() else { break };
            if codes.contains(code) {
                patterns.insert(code, String::new());
            }
        }
    }
    if !patterns.is_empty() {
        Python::attach(|py| -> PyResult<()> {
            let time_re = py.import("_strptime")?.getattr("TimeRE")?.call0()?;
            for (code, pattern) in &mut patterns {
                let body: String = time_re.get_item(code.to_string())?.extract()?;
                *pattern = format!("(?i:{body})");
            }
            Ok(())
        })?;
    }
    Ok(patterns)
}

pub(crate) fn locale_patterns(format: &str) -> PyResult<HashMap<char, String>> {
    let mut patterns = directive_patterns(format, "cxX")?;
    for pattern in patterns.values_mut() {
        *pattern = GROUP_NAME.replace_all(pattern, "(?:").into_owned();
    }
    Ok(patterns)
}

/// Use one-based months and ISO weekday numbers (Monday = 1).
pub(crate) fn calendar_names() -> PyResult<HashMap<(char, String), usize>> {
    Python::attach(|py| {
        let locale = py.import("_strptime")?.getattr("LocaleTime")?.call0()?;
        let mut names = HashMap::new();
        for (code, attr, start) in [
            ('b', "a_month", 1),
            ('B', "f_month", 1),
            ('a', "a_weekday", 0),
            ('A', "f_weekday", 0),
        ] {
            let table: Vec<String> = locale.getattr(attr)?.extract()?;
            for (number, name) in table.into_iter().skip(start).enumerate() {
                names.insert((code, name), number + 1);
            }
        }
        Ok(names)
    })
}

pub(crate) enum DirectiveMode {
    /// Preserve each whole directive for the strptime fallback.
    Parse,
    /// Capture individual components using strptime's preferred boundaries.
    Compact,
    /// Allow out-of-range components accepted by the outer structural regex.
    Structural,
}

pub(crate) fn directive_regex(
    format_str: &str,
    mode: DirectiveMode,
) -> PyResult<(Regex, Vec<char>)> {
    // The outer regex already enforced the caller's case setting. Match
    // literals the same way as strptime when splitting accepted input.
    let mut pattern = String::from(r"(?is)\A");
    // Greedy digit counts alone would split 930 as hour 93, minute 0.
    let bounded = !matches!(mode, DirectiveMode::Structural);
    let codes = if bounded { "cxXHIMSmdjUWGVu" } else { "cxX" };
    let patterns = directive_patterns(format_str, codes)?;
    let mut directives = Vec::new();
    let mut chars = format_str.chars();
    while let Some(ch) = chars.next() {
        if ch != '%' {
            pattern.push_str(&regex::escape(&ch.to_string()));
            continue;
        }
        let Some(code) = chars.next() else { break };
        if code == '%' {
            pattern.push('%');
            continue;
        }
        if matches!(code, 'x' | 'X' | 'c') && !matches!(mode, DirectiveMode::Parse) {
            // TimeRE already describes the locale's order, spacing and names.
            // Capture only date/time components, ignoring e.g. the weekday
            // in %c. Anonymous groups allow later directives to repeat them.
            let body = GROUP_NAME.replace_all(&patterns[&code], |group: &regex::Captures| {
                let component = group[1].chars().next().unwrap();
                if "YymbBdHIMSp".contains(component) {
                    directives.push(component);
                    "("
                } else {
                    "(?:"
                }
            });
            pattern.push_str(&body);
            continue;
        }
        directives.push(code);
        pattern.push('(');
        if bounded && code == 'z' {
            // The permissive outer pattern leaves validation to strptime.
            // Here an invalid seconds pair can instead belong to the next
            // directive. TimeRE's z pattern has additional capturing groups.
            pattern.push_str(r"(?:Z|[+-]\d{2}(?:[0-5]\d(?:[0-5]\d(?:\.\d{1,6})?)?|:[0-5]\d(?::[0-5]\d(?:\.\d{1,6})?)?))");
        } else if let Some(body) = patterns.get(&code) {
            pattern.push_str(&GROUP_NAME.replace_all(body, "(?:"));
        } else {
            pattern.push_str(&formatparse_core::strftime_to_regex(&format!("%{code}")));
        }
        pattern.push(')');
    }
    pattern.push_str(r"\z");
    let regex = Regex::new(&pattern).map_err(|e| regex_error(&e.to_string()))?;
    Ok((regex, directives))
}

/// strptime cannot compile two groups for the same directive. Extract the
/// last occurrence (as in the original fallback) and delegate all calendar,
/// meridiem and offset handling to the same parser as an ordinary format.
fn unique_directives(
    datetime: &Bound<'_, PyAny>,
    value: &str,
    format_str: &str,
) -> PyResult<(String, String)> {
    let (regex, directives) = directive_regex(format_str, DirectiveMode::Parse)?;
    let captures = regex.captures(value).ok_or_else(|| {
        pyo3::exceptions::PyValueError::new_err("Invalid repeated datetime format")
    })?;
    // Expand locale composites at their original position. Walking
    // backwards keeps the last value of each component and preserves the
    // relative order of alternative spellings such as %I %p and %H.
    let mut seen = std::collections::HashSet::new();
    let mut formats = Vec::new();
    let mut values = Vec::new();
    for (i, &code) in directives.iter().enumerate().rev() {
        let text = &captures[i + 1];
        let components = match code {
            'x' => "Ymd",
            'X' => "HMS",
            'c' => "YmdHMS",
            _ => {
                if seen.insert(code) {
                    formats.push(format!("%{code}"));
                    values.push(text.to_owned());
                } else if code == 'z' {
                    // Validate discarded offsets as well as the final one.
                    datetime.call_method1("strptime", (text, "%z"))?;
                }
                continue;
            }
        };
        let dt = datetime.call_method1("strptime", (text, format!("%{code}")))?;
        for part in components.chars().rev() {
            if seen.insert(part) {
                let fmt = format!("%{part}");
                values.push(dt.call_method1("strftime", (&fmt,))?.extract()?);
                formats.push(fmt);
            }
        }
    }
    formats.reverse();
    values.reverse();
    Ok((values.join(" "), formats.join(" ")))
}

/// Parse strftime-style datetime using Python's strptime
pub fn parse_strftime_datetime(py: Python, value: &str, format_str: &str) -> PyResult<Py<PyAny>> {
    let datetime_module = py.import("datetime")?;
    let datetime_class = datetime_module.getattr("datetime")?;
    // Consume escaped percent signs in pairs so %%z stays literal.
    let mut codes = format_str.chars();
    let mut has_time = false;
    let mut has_date = false;
    let mut has_year = false;
    let mut has_ordinal = false;
    while let Some(ch) = codes.next() {
        if ch == '%' {
            let Some(code) = codes.next() else { break };
            has_ordinal |= code == 'j';
            match code {
                'H' | 'I' | 'M' | 'S' | 'f' | 'p' | 'z' | 'X' => has_time = true,
                'Y' | 'y' | 'G' | 'x' => {
                    has_date = true;
                    has_year = true;
                }
                'c' => {
                    has_date = true;
                    has_time = true;
                    has_year = true;
                }
                'm' | 'd' | 'j' | 'b' | 'B' | 'a' | 'A' | 'w' | 'U' | 'W' | 'u' | 'V' => {
                    has_date = true
                }
                _ => {}
            }
        }
    }

    // Supply the year before resolving ordinal and week dates as well as
    // month/day combinations, before resolving duplicate directives.
    let with_year;
    let (value, format_str) = if has_date && !has_year {
        let year: i32 = datetime_class
            .call_method0("today")?
            .getattr("year")?
            .extract()?;
        with_year = (format!("{value} {year}"), format!("{format_str} %Y"));
        (with_year.0.as_str(), with_year.1.as_str())
    } else {
        (value, format_str)
    };

    let strptime = datetime_class.getattr("strptime")?;
    let dt = match strptime.call1((value, format_str)) {
        Ok(dt) => dt,
        Err(err) if err.to_string().contains("redefinition of group name") => {
            let (text, fmt) = unique_directives(&datetime_class, value, format_str)?;
            strptime.call1((text, fmt))?
        }
        Err(err)
            if has_date
                && !has_time
                && err.is_instance_of::<pyo3::exceptions::PyValueError>(py) =>
        {
            return Err(pyo3::exceptions::PyValueError::new_err(format!(
                "Invalid date format: {value} with format {format_str}"
            )));
        }
        Err(err) => return Err(err),
    };
    // strptime accepts day 366 of a common year as January 1 of the next
    // year. Only that date can be ambiguous with a valid ordinal of 1.
    if has_ordinal
        && dt.getattr("month")?.extract::<u8>()? == 1
        && dt.getattr("day")?.extract::<u8>()? == 1
    {
        let (regex, directives) = directive_regex(format_str, DirectiveMode::Parse)?;
        if let Some(index) = directives.iter().rposition(|&code| code == 'j') {
            if let Some(captures) = regex.captures(value) {
                if &captures[index + 1] == "366" {
                    return Err(pyo3::exceptions::PyValueError::new_err(
                        "Day 366 is only valid in a leap year",
                    ));
                }
            }
        }
    }
    match (has_date, has_time) {
        (false, true) => dt.call_method0("timetz")?.into_py_any(py),
        (true, false) => dt.call_method0("date")?.into_py_any(py),
        _ => Ok(dt.unbind()),
    }
}

/// Parse multiple strftime fragments (same logical field, pattern order) as one
/// datetime by joining values and formats with spaces and delegating to
/// [`parse_strftime_datetime`].
pub fn parse_merged_strftime_datetime(
    py: Python<'_>,
    parts: &[(String, String)],
) -> PyResult<Py<PyAny>> {
    if parts.is_empty() {
        return Err(PyErr::new::<pyo3::exceptions::PyValueError, _>(
            "merged strftime: empty fragment list",
        ));
    }
    let merged_fmt = parts
        .iter()
        .map(|(f, _)| f.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    let merged_val = parts
        .iter()
        .map(|(_, v)| v.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    parse_strftime_datetime(py, merged_val.as_str(), merged_fmt.as_str())
}
