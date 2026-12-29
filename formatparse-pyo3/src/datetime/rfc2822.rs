use crate::datetime::common::{get_abbreviated_month_map, parse_timezone};
use once_cell::sync::Lazy;
use pyo3::prelude::*;
use pyo3::IntoPyObjectExt;
use regex::Regex;

// Cached regex for RFC2822 datetime parsing
static RE_RFC2822: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"^(?:(Mon|Tue|Wed|Thu|Fri|Sat|Sun),\s+)?(\d{1,2})\s+(Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec)\s+(\d{4})\s+(\d{2}):(\d{2}):(\d{2})\s+([+-]\d{2}:?\d{2})$").unwrap()
});

/// Parse RFC2822 datetime string and return Python datetime object
/// Format: Mon, 21 Nov 2011 10:21:36 +1000
pub fn parse_rfc2822_datetime(py: Python, value: &str) -> PyResult<Py<PyAny>> {
    let datetime_module = py.import("datetime")?;
    let datetime_class = datetime_module.getattr("datetime")?;

    // Map month abbreviations to numbers
    let month_map = get_abbreviated_month_map();

    // Try with optional weekday prefix: Mon, 21 Nov 2011 10:21:36 +1000
    if let Some(caps) = RE_RFC2822.captures(value) {
        if let (
            Some(day_match),
            Some(month_match),
            Some(year_match),
            Some(hour_match),
            Some(minute_match),
            Some(second_match),
            Some(offset),
        ) = (
            caps.get(2),
            caps.get(3),
            caps.get(4),
            caps.get(5),
            caps.get(6),
            caps.get(7),
            caps.get(8),
        ) {
            let day: u8 = day_match
                .as_str()
                .parse()
                .map_err(|_| PyErr::new::<pyo3::exceptions::PyValueError, _>("Invalid day"))?;
            let month_name = month_match.as_str();
            let month = *month_map.get(month_name).ok_or_else(|| {
                PyErr::new::<pyo3::exceptions::PyValueError, _>(format!(
                    "Invalid month: {}",
                    month_name
                ))
            })?;
            let year: i32 = year_match
                .as_str()
                .parse()
                .map_err(|_| PyErr::new::<pyo3::exceptions::PyValueError, _>("Invalid year"))?;
            let hour: u8 = hour_match
                .as_str()
                .parse()
                .map_err(|_| PyErr::new::<pyo3::exceptions::PyValueError, _>("Invalid hour"))?;
            let minute: u8 = minute_match
                .as_str()
                .parse()
                .map_err(|_| PyErr::new::<pyo3::exceptions::PyValueError, _>("Invalid minute"))?;
            let second: u8 = second_match
                .as_str()
                .parse()
                .map_err(|_| PyErr::new::<pyo3::exceptions::PyValueError, _>("Invalid second"))?;

            let tzinfo = if offset.as_str() == "-0000" {
                // RFC 2822: UTC time with an unknown local timezone.
                py.None()
            } else {
                parse_timezone(py, offset.as_str())?
            };

            let dt = datetime_class.call1((year, month, day, hour, minute, second, 0, tzinfo))?;
            if let Some(weekday) = caps.get(1) {
                // RFC 2822 §3.3 uses the local date. weekday() is Monday-based and locale independent.
                const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
                let index: usize = dt.call_method0("weekday")?.extract()?;
                if WEEKDAYS.get(index).copied() != Some(weekday.as_str()) {
                    return Err(pyo3::exceptions::PyValueError::new_err(
                        "RFC 2822 weekday does not match the date",
                    ));
                }
            }
            return dt.into_py_any(py);
        }
    }

    Err(PyErr::new::<pyo3::exceptions::PyValueError, _>(format!(
        "Invalid RFC2822 datetime: {}",
        value
    )))
}
