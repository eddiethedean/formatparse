//! Shared builtin scalar conversion (raw batch path and Python path).

use crate::types::conversion::trim_string_or_multiline_value;
use formatparse_core::{FieldSpec, FieldType};

/// Rust scalar produced without calling Python (except via `to_py_object` later).
#[derive(Clone, Debug, PartialEq)]
pub enum ConvertedScalar {
    String(String),
    Integer(i64),
    BigInteger(String, char),
    Float(f64),
    Decimal(String),
    Boolean(bool),
}

/// Result of attempting builtin conversion before the Python-specific path.
#[derive(Clone, Debug, PartialEq)]
pub enum ConvertOutcome {
    Ok(ConvertedScalar),
    /// Datetime, custom, nested, or other types that need GIL / callables.
    NeedsPython,
    /// Builtin type but text did not parse.
    Err(String),
}

/// Strip leading `=`-alignment fill characters while keeping at least `min_digits`
/// trailing characters required by the integer regex.
fn trim_integer_fill(text: &str, fill: char, min_digits: usize, case_sensitive: bool) -> &str {
    let mut rest = text;
    let mut remaining = text.chars().count();
    while remaining > min_digits {
        match rest.chars().next() {
            Some(first) if match_fill_char(first, fill, case_sensitive) => {
                rest = &rest[first.len_utf8()..];
                remaining -= 1;
            }
            _ => break,
        }
    }
    rest
}

/// Parse integer text using the same rules as the legacy raw/Python paths.
pub fn parse_integer_text(
    spec: &FieldSpec,
    value: &str,
    case_sensitive: bool,
) -> Result<i64, String> {
    if spec.fill.is_none() && spec.alignment != Some('=') && spec.original_type_char.is_none() {
        if let Ok(n) = value.trim().parse::<i64>() {
            return Ok(n);
        }
    }

    let mut trimmed_str = value.trim().to_string();
    // Zero fill is left alone: leading zeros don't change the value, and removing
    // them would eat the value 0 itself and the 0 of a 0x/0o/0b prefix.
    let fill = spec.fill.filter(|&fill_ch| fill_ch != '0');
    if let (Some(fill_ch), Some('=')) = (fill, spec.alignment) {
        let min_digits = formatparse_core::integer_min_digits(spec);
        if trimmed_str.starts_with('-') || trimmed_str.starts_with('+') {
            let sign_char = &trimmed_str[..1];
            let rest = trim_integer_fill(&trimmed_str[1..], fill_ch, min_digits, case_sensitive);
            trimmed_str = format!("{sign_char}{rest}");
        } else {
            trimmed_str =
                trim_integer_fill(&trimmed_str, fill_ch, min_digits, case_sensitive).to_string();
        }
    }

    // Decimal fields accept padding between the sign and the digits.
    let sign_len = usize::from(trimmed_str.starts_with(['-', '+']));
    let body = trimmed_str[sign_len..].trim_start_matches([' ', '\t']);
    let (digits, radix) = if body.starts_with("0x") || body.starts_with("0X") {
        (&body[2..], 16)
    } else if body.starts_with("0o") || body.starts_with("0O") {
        (&body[2..], 8)
    } else if matches!(spec.original_type_char, Some('x' | 'X')) {
        // In a hex field, the B in 0B is a digit.
        (body, 16)
    } else if body.starts_with("0b") || body.starts_with("0B") {
        (&body[2..], 2)
    } else {
        let radix = match spec.original_type_char {
            Some('b') => 2,
            Some('o') => 8,
            _ => 10,
        };
        (body, radix)
    };

    // Keep the sign when parsing. The magnitude of i64::MIN exceeds i64::MAX.
    let digit_start = trimmed_str.len() - digits.len();
    trimmed_str.replace_range(sign_len..digit_start, "");
    i64::from_str_radix(&trimmed_str, radix)
        .map_err(|_| format!("Could not convert '{}' to integer", value))
}

// The outer regex already enforced case sensitivity. Use the captured
// character's actual width when stripping case variants such as K and K.
pub(crate) fn decimal_fill(fill: char) -> impl Fn(char) -> bool + Copy {
    move |c: char| {
        c.eq_ignore_ascii_case(&fill)
            || ((!c.is_ascii() || !fill.is_ascii())
                && (c.to_lowercase().eq(fill.to_lowercase())
                    || c.to_uppercase().eq(fill.to_uppercase())))
    }
}

// Leading padding is scanned during both conversion and overlap retries.
// Skip ASCII runs by byte, then resume at the first possible Unicode fold.
pub(crate) fn trim_decimal_start(text: &str, fill: char) -> &str {
    if fill.is_ascii() {
        let n = text
            .bytes()
            .take_while(|b| b.eq_ignore_ascii_case(&(fill as u8)))
            .count();
        let rest = &text[n..];
        if rest.as_bytes().first().is_none_or(u8::is_ascii) {
            return rest;
        }
        return rest.trim_start_matches(decimal_fill(fill));
    }
    text.trim_start_matches(decimal_fill(fill))
}

// A fill may also be a sign, digit or part of a special value. Prefer
// an intact numeric token over stripping characters from that token.
pub(crate) fn decimal_text(padding: Option<(char, char)>, text: &str) -> String {
    let Some((align, fill)) = padding else {
        return text.to_owned();
    };
    static TOKEN: once_cell::sync::Lazy<regex::Regex> = once_cell::sync::Lazy::new(|| {
        regex::Regex::new(r"(?i)^[-+ ]?(?:(?:\d+(?:\.\d*)?|\.\d+)(?:e[+-]?\d+)?|inf|nan)$").unwrap()
    });
    if TOKEN.is_match(text) {
        return text.to_owned();
    }

    // Keep the sign outside the fill for '=' alignment.
    let sign = usize::from(align == '=' && text.starts_with(['+', '-', ' ']));
    let (prefix, body) = text.split_at(sign);
    // At most one character from a non-numeric padding run can be
    // part of a sign, decimal point, INF or NAN. Try both edges together
    // for centered values, keeping the longest valid spelling first.
    let is_fill = decimal_fill(fill);
    let left = if align == '<' {
        0
    } else {
        body.len() - trim_decimal_start(body, fill).len()
    };
    let right = if matches!(align, '<' | '^') {
        body.trim_end_matches(is_fill).len()
    } else {
        body.len()
    };
    let last_left = body[..left]
        .char_indices()
        .next_back()
        .map_or(0, |(i, _)| i);
    let first_right = right + body[right..].chars().next().map_or(0, char::len_utf8);
    for start in [0, last_left, left] {
        for end in [body.len(), first_right, right] {
            let Some(token) = body.get(start..end) else {
                continue;
            };
            if sign > 0 && token.starts_with(['+', '-', ' ']) {
                continue;
            }
            if TOKEN.is_match(token) {
                return format!("{prefix}{token}");
            }
        }
    }
    text.to_owned()
}

pub(crate) fn match_fill_char(ch: char, fill: char, case_sensitive: bool) -> bool {
    if case_sensitive {
        ch == fill
    } else {
        decimal_fill(fill)(ch)
    }
}

pub(crate) fn trim_fill_start(text: &str, fill: char, case_sensitive: bool) -> &str {
    match text.chars().next() {
        Some(first) if match_fill_char(first, fill, case_sensitive) => {
            text.trim_start_matches(first)
        }
        _ => text,
    }
}

pub(crate) fn trim_fill_end(text: &str, fill: char, case_sensitive: bool) -> &str {
    match text.chars().next_back() {
        Some(last) if match_fill_char(last, fill, case_sensitive) => text.trim_end_matches(last),
        _ => text,
    }
}

pub(crate) fn is_plain_integer(text: &str) -> bool {
    let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

/// Convert captured text for builtin field types without Python callables.
pub fn convert_builtin_scalar(
    spec: &FieldSpec,
    value: &str,
    case_sensitive: bool,
) -> ConvertOutcome {
    match &spec.field_type {
        FieldType::String => {
            let t = trim_string_or_multiline_value(spec, value, case_sensitive);
            ConvertOutcome::Ok(ConvertedScalar::String(t.into_owned()))
        }
        FieldType::Multiline => {
            let folded = formatparse_core::normalize_input_line_continuations(value);
            let t = trim_string_or_multiline_value(spec, folded.as_str(), case_sensitive);
            ConvertOutcome::Ok(ConvertedScalar::String(t.into_owned()))
        }
        FieldType::IndentBlock => {
            let folded = formatparse_core::normalize_input_line_continuations(value);
            let t = trim_string_or_multiline_value(spec, folded.as_str(), case_sensitive);
            ConvertOutcome::Ok(ConvertedScalar::String(
                formatparse_core::strip_common_indent(t.as_ref()),
            ))
        }
        FieldType::Integer => match parse_integer_text(spec, value, case_sensitive) {
            Ok(n) => ConvertOutcome::Ok(ConvertedScalar::Integer(n)),
            Err(e) => ConvertOutcome::Err(e),
        },
        // Preserve the original digits and exponent for decimal.Decimal, including scans.
        FieldType::Float if spec.original_type_char == Some('F') => ConvertOutcome::Ok(
            ConvertedScalar::Decimal(decimal_text(spec.decimal_padding(), value)),
        ),
        FieldType::Float => match value.parse::<f64>() {
            Ok(n) => ConvertOutcome::Ok(ConvertedScalar::Float(n)),
            Err(_) => match value.trim().parse::<f64>() {
                Ok(n) => ConvertOutcome::Ok(ConvertedScalar::Float(n)),
                Err(_) => ConvertOutcome::Err(format!("Could not convert '{}' to float", value)),
            },
        },
        FieldType::Boolean => {
            let b = match value.len() {
                1 => value == "1",
                2 => matches!(value, "on" | "ON"),
                3 => matches!(value, "yes" | "YES"),
                4 => matches!(value, "true" | "TRUE"),
                _ => {
                    let lower = value.to_lowercase();
                    matches!(lower.as_str(), "true" | "1" | "yes" | "on")
                }
            };
            ConvertOutcome::Ok(ConvertedScalar::Boolean(b))
        }
        FieldType::Letters
        | FieldType::Word
        | FieldType::NonLetters
        | FieldType::NonWhitespace
        | FieldType::NonDigits => ConvertOutcome::Ok(ConvertedScalar::String(value.to_string())),
        FieldType::NumberWithThousands => {
            let cleaned = value.trim().replace(",", "").replace(".", "");
            match cleaned.parse::<i64>() {
                Ok(n) => ConvertOutcome::Ok(ConvertedScalar::Integer(n)),
                Err(_) => ConvertOutcome::Err(format!(
                    "Could not convert '{}' to number with thousands",
                    value
                )),
            }
        }
        FieldType::Scientific => match value.parse::<f64>() {
            Ok(n) => ConvertOutcome::Ok(ConvertedScalar::Float(n)),
            Err(_) => ConvertOutcome::Err(format!(
                "Could not convert '{}' to scientific notation",
                value
            )),
        },
        FieldType::GeneralNumber => {
            let trimmed = value.trim();
            let lower = trimmed.to_lowercase();
            if lower == "nan" {
                ConvertOutcome::Ok(ConvertedScalar::Float(f64::NAN))
            } else if lower == "inf" || lower == "+inf" {
                ConvertOutcome::Ok(ConvertedScalar::Float(f64::INFINITY))
            } else if lower == "-inf" {
                ConvertOutcome::Ok(ConvertedScalar::Float(f64::NEG_INFINITY))
            } else if let Ok(n) = trimmed.parse::<i64>() {
                ConvertOutcome::Ok(ConvertedScalar::Integer(n))
            } else if is_plain_integer(trimmed) {
                // Preserve the digits for Python's int even when the value exceeds i64.
                ConvertOutcome::Ok(ConvertedScalar::BigInteger(
                    trimmed.to_owned(),
                    spec.original_type_char.unwrap_or('g'),
                ))
            } else if let Ok(n) = trimmed.parse::<f64>() {
                ConvertOutcome::Ok(ConvertedScalar::Float(n))
            } else {
                ConvertOutcome::Err(format!("Could not convert '{}' to number", value))
            }
        }
        FieldType::Percentage => {
            let trimmed = value.trim_end_matches('%').trim();
            match trimmed.parse::<f64>() {
                Ok(n) => ConvertOutcome::Ok(ConvertedScalar::Float(n / 100.0)),
                Err(_) => {
                    ConvertOutcome::Err(format!("Could not convert '{}' to percentage", value))
                }
            }
        }
        FieldType::BracedContent => ConvertOutcome::Ok(ConvertedScalar::String(value.to_string())),
        FieldType::DateTimeISO
        | FieldType::DateTimeRFC2822
        | FieldType::DateTimeGlobal
        | FieldType::DateTimeUS
        | FieldType::DateTimeCtime
        | FieldType::DateTimeHTTP
        | FieldType::DateTimeTime
        | FieldType::DateTimeSystem
        | FieldType::DateTimeStrftime
        | FieldType::Custom(_)
        | FieldType::Nested => ConvertOutcome::NeedsPython,
    }
}

impl ConvertedScalar {
    pub fn to_py_object(
        &self,
        py: pyo3::Python<'_>,
    ) -> pyo3::PyResult<pyo3::Py<pyo3::types::PyAny>> {
        use pyo3::IntoPyObjectExt;
        match self {
            ConvertedScalar::String(s) => s.into_py_any(py),
            ConvertedScalar::Integer(n) => n.into_py_any(py),
            ConvertedScalar::BigInteger(s, _) => crate::types::conversion::int_from_text(py, s),
            ConvertedScalar::Float(f) => f.into_py_any(py),
            ConvertedScalar::Decimal(s) => crate::types::conversion::decimal_from_text(py, s),
            ConvertedScalar::Boolean(b) => b.into_py_any(py),
        }
    }

    pub fn to_raw_value(&self) -> crate::parser::raw_match::RawValue {
        use crate::parser::raw_match::RawValue;
        match self {
            ConvertedScalar::String(s) => RawValue::String(s.clone()),
            ConvertedScalar::Integer(n) => RawValue::Integer(*n),
            ConvertedScalar::BigInteger(s, spec) => RawValue::BigInteger(s.clone(), *spec),
            ConvertedScalar::Float(f) => RawValue::Float(*f),
            ConvertedScalar::Decimal(s) => RawValue::Decimal(s.clone()),
            ConvertedScalar::Boolean(b) => RawValue::Boolean(*b),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bounded_fill_spec(
        fill: char,
        width: Option<usize>,
        precision: Option<usize>,
        type_char: char,
    ) -> FieldSpec {
        FieldSpec {
            field_type: FieldType::Integer,
            alignment: Some('='),
            fill: Some(fill),
            width,
            precision,
            original_type_char: Some(type_char),
            ..FieldSpec::default()
        }
    }

    #[test]
    fn parse_integer_text_preserves_required_digits_matching_fill() {
        let dec = bounded_fill_spec('1', Some(2), Some(2), 'd');
        assert_eq!(parse_integer_text(&dec, "12", true), Ok(12));
        assert_eq!(parse_integer_text(&dec, "112", true), Ok(12));
        assert_eq!(parse_integer_text(&dec, "-12", true), Ok(-12));
        assert_eq!(parse_integer_text(&dec, "-112", true), Ok(-12));
        assert_eq!(parse_integer_text(&dec, "11", true), Ok(11));
        assert_eq!(parse_integer_text(&dec, "111", true), Ok(11));
        assert_eq!(parse_integer_text(&dec, "10x12", true), Ok(18));

        let hex = bounded_fill_spec('a', Some(2), Some(2), 'x');
        assert_eq!(parse_integer_text(&hex, "af", true), Ok(175));
        assert_eq!(parse_integer_text(&hex, "aaf", true), Ok(175));
        assert_eq!(parse_integer_text(&hex, "aa", true), Ok(170));
        assert_eq!(parse_integer_text(&hex, "0xaf", true), Ok(175));
        assert_eq!(parse_integer_text(&hex, "a0xaf", true), Ok(175));
        assert_eq!(parse_integer_text(&hex, "-af", true), Ok(-175));

        let width_only = bounded_fill_spec('1', Some(2), None, 'd');
        assert_eq!(parse_integer_text(&width_only, "1", true), Ok(1));
        assert_eq!(parse_integer_text(&width_only, "11", true), Ok(1));
    }
}
