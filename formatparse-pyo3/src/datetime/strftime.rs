use crate::datetime::common::get_month_map;
use crate::error::regex_error;
use pyo3::prelude::*;
use pyo3::IntoPyObjectExt;
use regex::Regex;

/// Check if a PyErr is a regex group redefinition error from strptime
fn is_regex_group_redefinition_error(err: &PyErr) -> bool {
    let err_str = err.to_string();
    err_str.contains("redefinition of group name") || err_str.contains("re.error")
}

/// Fallback parser for strftime format strings when strptime fails due to regex group conflicts
/// This manually parses the format string and extracts datetime components
fn parse_strftime_fallback(py: Python, value: &str, format_str: &str) -> PyResult<Py<PyAny>> {
    let datetime_module = py.import("datetime")?;
    let datetime_class = datetime_module.getattr("datetime")?;
    let date_class = datetime_module.getattr("date")?;
    let time_class = datetime_module.getattr("time")?;

    // Month name mapping
    let month_map = get_month_map();

    // Build a regex with capturing groups for format codes we need to extract
    let mut regex_parts = Vec::new();
    let mut format_code_groups: Vec<(char, usize)> = Vec::new();
    let mut group_index = 1;

    let mut chars = format_str.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '%' {
            if let Some(next_ch) = chars.next() {
                match next_ch {
                    'Y' => {
                        regex_parts.push(r"(\d{4})".to_string());
                        format_code_groups.push(('Y', group_index));
                        group_index += 1;
                    }
                    'y' => {
                        regex_parts.push(r"(\d{2})".to_string());
                        format_code_groups.push(('y', group_index));
                        group_index += 1;
                    }
                    'm' => {
                        regex_parts.push(r"(\d{1,2})".to_string());
                        format_code_groups.push(('m', group_index));
                        group_index += 1;
                    }
                    'd' => {
                        regex_parts.push(r"(\d{1,2})".to_string());
                        format_code_groups.push(('d', group_index));
                        group_index += 1;
                    }
                    'H' => {
                        regex_parts.push(r"(\d{1,2})".to_string());
                        format_code_groups.push(('H', group_index));
                        group_index += 1;
                    }
                    'M' => {
                        regex_parts.push(r"(\d{1,2})".to_string());
                        format_code_groups.push(('M', group_index));
                        group_index += 1;
                    }
                    'S' => {
                        regex_parts.push(r"(\d{1,2})".to_string());
                        format_code_groups.push(('S', group_index));
                        group_index += 1;
                    }
                    'f' => {
                        regex_parts.push(r"(\d{1,6})".to_string());
                        format_code_groups.push(('f', group_index));
                        group_index += 1;
                    }
                    'z' => {
                        regex_parts
                            .push(format!("({})", formatparse_core::strftime_to_regex("%z")));
                        format_code_groups.push(('z', group_index));
                        group_index += 1;
                    }
                    'b' | 'h' => {
                        regex_parts.push(r"([A-Za-z]{3})".to_string());
                        format_code_groups.push(('b', group_index));
                        group_index += 1;
                    }
                    'B' => {
                        regex_parts.push(r"([A-Za-z]+)".to_string());
                        format_code_groups.push(('B', group_index));
                        group_index += 1;
                    }
                    'a' | 'A' | 'w' | 'j' | 'U' | 'W' | 'c' | 'x' | 'X' | '%' => {
                        // These are matched but we don't need to extract them for datetime construction
                        let pattern = match next_ch {
                            'a' => r"[A-Za-z]{3}",
                            'A' => r"[A-Za-z]+",
                            'w' => r"\d",
                            'j' => r"\d{1,3}",
                            'U' | 'W' => r"\d{2}",
                            'c' | 'x' | 'X' => r".+",
                            '%' => "%",
                            _ => ".+?",
                        };
                        regex_parts.push(pattern.to_string());
                    }
                    _ => {
                        regex_parts.push(r".+?".to_string());
                    }
                }
            }
        } else {
            regex_parts.push(regex::escape(&ch.to_string()));
        }
    }

    let full_regex = format!("^{}$", regex_parts.join(""));
    let re = Regex::new(&full_regex).map_err(|e| regex_error(&e.to_string()))?;

    let captures = re.captures(value).ok_or_else(|| {
        PyErr::new::<pyo3::exceptions::PyValueError, _>(format!(
            "Value '{}' does not match format '{}'",
            value, format_str
        ))
    })?;

    // Extract datetime components
    let mut year: Option<i32> = None;
    let mut month: Option<u8> = None;
    let mut day: Option<u8> = None;
    let mut hour: Option<u8> = None;
    let mut minute: Option<u8> = None;
    let mut second: Option<u8> = None;
    let mut microsecond: Option<u32> = None;
    let mut tzinfo = py.None();

    for (code, group_idx) in format_code_groups {
        if let Some(cap) = captures.get(group_idx) {
            let val_str = cap.as_str();
            match code {
                'Y' => {
                    year = Some(val_str.parse().map_err(|_| {
                        PyErr::new::<pyo3::exceptions::PyValueError, _>("Invalid year")
                    })?);
                }
                'y' => {
                    let yy: i32 = val_str.parse().map_err(|_| {
                        PyErr::new::<pyo3::exceptions::PyValueError, _>("Invalid year")
                    })?;
                    // Convert 2-digit year to 4-digit (assume 2000s for 00-68, 1900s for 69-99)
                    year = Some(if yy <= 68 { 2000 + yy } else { 1900 + yy });
                }
                'm' => {
                    month = Some(val_str.parse().map_err(|_| {
                        PyErr::new::<pyo3::exceptions::PyValueError, _>("Invalid month")
                    })?);
                }
                'd' => {
                    day = Some(val_str.parse().map_err(|_| {
                        PyErr::new::<pyo3::exceptions::PyValueError, _>("Invalid day")
                    })?);
                }
                'H' => {
                    hour = Some(val_str.parse().map_err(|_| {
                        PyErr::new::<pyo3::exceptions::PyValueError, _>("Invalid hour")
                    })?);
                }
                'M' => {
                    minute = Some(val_str.parse().map_err(|_| {
                        PyErr::new::<pyo3::exceptions::PyValueError, _>("Invalid minute")
                    })?);
                }
                'S' => {
                    second = Some(val_str.parse().map_err(|_| {
                        PyErr::new::<pyo3::exceptions::PyValueError, _>("Invalid second")
                    })?);
                }
                'f' => {
                    // Pad microseconds to 6 digits
                    let micros_str = if val_str.len() > 6 {
                        &val_str[..6]
                    } else {
                        val_str
                    };
                    let padded = format!("{:0<6}", micros_str);
                    microsecond = Some(padded.parse().map_err(|_| {
                        PyErr::new::<pyo3::exceptions::PyValueError, _>("Invalid microsecond")
                    })?);
                }
                'z' => {
                    tzinfo = datetime_class
                        .call_method1("strptime", (val_str, "%z"))?
                        .getattr("tzinfo")?
                        .unbind();
                }
                'b' | 'B' => {
                    month = month_map.get(val_str).copied();
                }
                _ => {}
            }
        }
    }

    // Determine what to return based on what components we have
    let has_time = hour.is_some()
        || minute.is_some()
        || second.is_some()
        || microsecond.is_some()
        || !tzinfo.is_none(py);
    let has_date = year.is_some() || month.is_some() || day.is_some();

    if has_time && !has_date {
        // Time only
        let time_obj = time_class.call1((
            hour.unwrap_or(0),
            minute.unwrap_or(0),
            second.unwrap_or(0),
            microsecond.unwrap_or(0),
            tzinfo,
        ))?;
        Ok(time_obj.into_py_any(py)?)
    } else if has_date && !has_time {
        // Date only
        let year_val = year.unwrap_or(1970);
        let month_val = month.unwrap_or(1);
        let day_val = day.unwrap_or(1);
        let date = date_class.call1((year_val, month_val, day_val))?;
        Ok(date.into_py_any(py)?)
    } else {
        // Both date and time (or neither - default to datetime)
        let year_val = year.unwrap_or(1970);
        let month_val = month.unwrap_or(1);
        let day_val = day.unwrap_or(1);
        let dt = datetime_class.call1((
            year_val,
            month_val,
            day_val,
            hour.unwrap_or(0),
            minute.unwrap_or(0),
            second.unwrap_or(0),
            microsecond.unwrap_or(0),
            tzinfo,
        ))?;
        Ok(dt.into_py_any(py)?)
    }
}

/// Parse strftime-style datetime using Python's strptime
pub fn parse_strftime_datetime(py: Python, value: &str, format_str: &str) -> PyResult<Py<PyAny>> {
    let datetime_module = py.import("datetime")?;
    let datetime_class = datetime_module.getattr("datetime")?;
    let date_class = datetime_module.getattr("date")?;
    // Consume escaped percent signs in pairs so %%z stays literal.
    let mut codes = format_str.chars();
    let mut has_time = false;
    let mut has_date = false;
    let mut has_year = false;
    while let Some(ch) = codes.next() {
        if ch == '%' {
            match codes.next() {
                Some('H' | 'I' | 'M' | 'S' | 'f' | 'p' | 'z' | 'X') => has_time = true,
                Some('Y' | 'y' | 'G' | 'x') => {
                    has_date = true;
                    has_year = true;
                }
                Some('c') => {
                    has_date = true;
                    has_time = true;
                    has_year = true;
                }
                Some('m' | 'd' | 'j' | 'b' | 'B' | 'a' | 'A' | 'w' | 'U' | 'W' | 'u' | 'V') => {
                    has_date = true
                }
                _ => {}
            }
        }
    }

    if has_time && !has_date {
        // strptime supplies defaults for omitted components. Parse the text
        // unchanged so a colon in the offset cannot be mistaken for a separator.
        match datetime_class.call_method1("strptime", (value, format_str)) {
            Ok(dt) => Ok(dt.call_method0("timetz")?.unbind()),
            Err(e) if is_regex_group_redefinition_error(&e) => {
                parse_strftime_fallback(py, value, format_str)
            }
            Err(e) => Err(e),
        }
    } else if has_date && !has_time {
        // Date-only: parse and return date object
        // Handle %j (day of year) specially
        if format_str.contains("%j") {
            // Parse day of year format
            if let Ok(re) = Regex::new(r"^(\d{4})/(\d{1,3})$") {
                if let Some(caps) = re.captures(value) {
                    let year: i32 = caps.get(1).unwrap().as_str().parse().map_err(|_| {
                        PyErr::new::<pyo3::exceptions::PyValueError, _>("Invalid year")
                    })?;
                    let day_of_year: u16 = caps.get(2).unwrap().as_str().parse().map_err(|_| {
                        PyErr::new::<pyo3::exceptions::PyValueError, _>("Invalid day of year")
                    })?;
                    // Create date from year and day of year
                    let jan1 = date_class.call1((year, 1, 1))?;
                    let timedelta = datetime_module.getattr("timedelta")?;
                    let days = timedelta.call1((day_of_year as i32 - 1,))?;
                    let add_method = jan1.getattr("__add__")?;
                    let result_date = add_method.call1((days,))?;
                    return result_date.into_py_any(py);
                }
            }
            // Handle %j without year (use current year)
            if let Ok(re) = Regex::new(r"^(\d{1,3})$") {
                if let Some(caps) = re.captures(value) {
                    let today = datetime_class.call_method0("today")?;
                    let year: i32 = today.getattr("year")?.extract()?;
                    let day_of_year: u16 = caps.get(1).unwrap().as_str().parse().map_err(|_| {
                        PyErr::new::<pyo3::exceptions::PyValueError, _>("Invalid day of year")
                    })?;
                    let jan1 = date_class.call1((year, 1, 1))?;
                    let timedelta = datetime_module.getattr("timedelta")?;
                    let days = timedelta.call1((day_of_year as i32 - 1,))?;
                    let add_method = jan1.getattr("__add__")?;
                    let result_date = add_method.call1((days,))?;
                    return result_date.into_py_any(py);
                }
            }
        }

        // Use datetime.strptime for parsing dates
        // Try with the original format first
        let strptime = datetime_class.getattr("strptime")?;
        match strptime.call1((value, format_str)) {
            Ok(dt) => {
                // Convert datetime to date
                let year: i32 = dt.getattr("year")?.extract()?;
                let month: u8 = dt.getattr("month")?.extract()?;
                let day: u8 = dt.getattr("day")?.extract()?;
                let date = date_class.call1((year, month, day))?;
                Ok(date.into_py_any(py)?)
            }
            Err(e) => {
                // Check if this is a regex group redefinition error
                if is_regex_group_redefinition_error(&e) {
                    // Fall back to manual parsing
                    return parse_strftime_fallback(py, value, format_str);
                }
                // If strptime fails for other reasons, try to parse manually for flexible formats
                // Handle single-digit months/days by trying flexible parsing
                // For formats like %Y/%m/%d, try to parse with regex
                if format_str.contains("%Y")
                    && format_str.contains("%m")
                    && format_str.contains("%d")
                {
                    // Try to parse YYYY/MM/DD or YYYY/M/D format (flexible separators)
                    // Match the separator used in format_str
                    let sep = if format_str.contains('/') {
                        "/"
                    } else if format_str.contains('-') {
                        "-"
                    } else {
                        "/"
                    };
                    let pattern = format!(
                        r"^(\d{{4}})\{}(\d{{1,2}})\{}(\d{{1,2}})$",
                        regex::escape(sep),
                        regex::escape(sep)
                    );
                    if let Ok(re) = Regex::new(&pattern) {
                        if let Some(caps) = re.captures(value) {
                            let year: i32 =
                                caps.get(1).unwrap().as_str().parse().map_err(|_| {
                                    PyErr::new::<pyo3::exceptions::PyValueError, _>("Invalid year")
                                })?;
                            let month: u8 =
                                caps.get(2).unwrap().as_str().parse().map_err(|_| {
                                    PyErr::new::<pyo3::exceptions::PyValueError, _>("Invalid month")
                                })?;
                            let day: u8 = caps.get(3).unwrap().as_str().parse().map_err(|_| {
                                PyErr::new::<pyo3::exceptions::PyValueError, _>("Invalid day")
                            })?;
                            let date = date_class.call1((year, month, day))?;
                            return date.into_py_any(py);
                        }
                    }
                }
                // If all else fails, return the original error
                Err(PyErr::new::<pyo3::exceptions::PyValueError, _>(format!(
                    "Invalid date format: {} with format {}",
                    value, format_str
                )))
            }
        }
    } else {
        // Resolve week and ordinal dates in the current year, before strptime
        // computes the calendar day using its default year of 1900.
        let strptime = datetime_class.getattr("strptime")?;
        let parsed = if has_date && !has_year {
            let year: i32 = datetime_class
                .call_method0("today")?
                .getattr("year")?
                .extract()?;
            strptime.call1((format!("{value} {year}"), format!("{format_str} %Y")))
        } else {
            strptime.call1((value, format_str))
        };
        match parsed {
            Ok(dt) => Ok(dt.into_py_any(py)?),
            Err(e) => {
                // Check if this is a regex group redefinition error
                if is_regex_group_redefinition_error(&e) {
                    // Fall back to manual parsing
                    parse_strftime_fallback(py, value, format_str)
                } else {
                    Err(e)
                }
            }
        }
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
