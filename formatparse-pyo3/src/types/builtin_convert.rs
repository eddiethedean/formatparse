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
fn trim_integer_fill(text: &str, fill: char, min_digits: usize) -> &str {
    if !text.starts_with(fill) {
        return text;
    }
    let mut rest = text;
    let mut remaining = text.chars().count();
    while remaining > min_digits {
        let Some(next) = rest.strip_prefix(fill) else {
            break;
        };
        rest = next;
        remaining -= 1;
    }
    rest
}

/// Parse integer text using the same rules as the legacy raw/Python paths.
pub fn parse_integer_text(spec: &FieldSpec, value: &str) -> Result<i64, String> {
    if spec.fill.is_none()
        && spec.alignment != Some('=')
        && spec.original_type_char.is_none()
        && !spec.grouping
    {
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
            let rest = trim_integer_fill(&trimmed_str[1..], fill_ch, min_digits);
            trimmed_str = format!("{sign_char}{rest}");
        } else {
            trimmed_str = trim_integer_fill(&trimmed_str, fill_ch, min_digits).to_string();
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
    if spec.grouping && radix == 10 {
        trimmed_str.retain(|c| c != ',');
    }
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

/// Normalize non-ASCII Unicode decimal digits (`Nd`) to ASCII `'0'..='9'`.
/// Returns `Cow::Borrowed` without allocating when the input is pure ASCII.
fn normalize_unicode_decimal_digits(value: &str) -> std::borrow::Cow<'_, str> {
    if value.is_ascii() {
        return std::borrow::Cow::Borrowed(value);
    }
    const ZEROS: &[u32] = &[
        0x0660, 0x06F0, 0x07C0, 0x0966, 0x09E6, 0x0A66, 0x0AE6, 0x0B66, 0x0BE6, 0x0C66, 0x0CE6,
        0x0D66, 0x0DE6, 0x0E50, 0x0ED0, 0x0F20, 0x1040, 0x1090, 0x17E0, 0x1810, 0x1946, 0x19D0,
        0x1A80, 0x1A90, 0x1B50, 0x1BB0, 0x1C40, 0x1C50, 0xA620, 0xA8D0, 0xA900, 0xA9D0, 0xA9F0,
        0xAA50, 0xABF0, 0xFF10, 0x104A0, 0x10D30, 0x11066, 0x110F0, 0x11136, 0x111D0, 0x112F0,
        0x11450, 0x114D0, 0x11650, 0x116C0, 0x11730, 0x118E0, 0x11950, 0x11C50, 0x11D50, 0x11DA0,
        0x11F50, 0x16A60, 0x16AC0, 0x16B50, 0x1D7CE, 0x1D7D8, 0x1D7E2, 0x1D7EC, 0x1D7F6, 0x1E140,
        0x1E2F0, 0x1E4F0, 0x1E950, 0x1FBF0,
    ];
    let mut out = String::with_capacity(value.len());
    let mut changed = false;
    for ch in value.chars() {
        let cp = ch as u32;
        if cp >= 0x0660 {
            let idx = ZEROS.partition_point(|&z| z <= cp);
            if idx > 0 {
                let offset = cp - ZEROS[idx - 1];
                if offset < 10 {
                    out.push((b'0' + offset as u8) as char);
                    changed = true;
                    continue;
                }
            }
        }
        out.push(ch);
    }
    if changed {
        std::borrow::Cow::Owned(out)
    } else {
        std::borrow::Cow::Borrowed(value)
    }
}

pub(crate) fn is_plain_integer(text: &str) -> bool {
    let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

/// Convert captured text for builtin field types without Python callables.
pub fn convert_builtin_scalar(spec: &FieldSpec, value: &str) -> ConvertOutcome {
    match &spec.field_type {
        FieldType::String => {
            let t = trim_string_or_multiline_value(spec, value);
            ConvertOutcome::Ok(ConvertedScalar::String(t.into_owned()))
        }
        FieldType::Multiline => {
            let folded = formatparse_core::normalize_input_line_continuations(value);
            let t = trim_string_or_multiline_value(spec, folded.as_str());
            ConvertOutcome::Ok(ConvertedScalar::String(t.into_owned()))
        }
        FieldType::IndentBlock => {
            let folded = formatparse_core::normalize_input_line_continuations(value);
            let t = trim_string_or_multiline_value(spec, folded.as_str());
            ConvertOutcome::Ok(ConvertedScalar::String(
                formatparse_core::strip_common_indent(t.as_ref()),
            ))
        }
        FieldType::Integer => match parse_integer_text(spec, value) {
            Ok(n) => ConvertOutcome::Ok(ConvertedScalar::Integer(n)),
            Err(e) => ConvertOutcome::Err(e),
        },
        // Preserve the original digits and exponent for decimal.Decimal, including scans.
        FieldType::Float if spec.original_type_char == Some('F') => {
            let cleaned: std::borrow::Cow<'_, str> = if spec.grouping {
                std::borrow::Cow::Owned(value.replace(',', ""))
            } else {
                std::borrow::Cow::Borrowed(value)
            };
            ConvertOutcome::Ok(ConvertedScalar::Decimal(decimal_text(
                spec.decimal_padding(),
                &cleaned,
            )))
        }
        FieldType::Float => {
            let cleaned: std::borrow::Cow<'_, str> = if spec.grouping {
                std::borrow::Cow::Owned(value.replace(',', ""))
            } else {
                std::borrow::Cow::Borrowed(value)
            };
            let norm = normalize_unicode_decimal_digits(&cleaned);
            match norm.parse::<f64>() {
                Ok(n) => ConvertOutcome::Ok(ConvertedScalar::Float(n)),
                Err(_) => match norm.trim().parse::<f64>() {
                    Ok(n) => ConvertOutcome::Ok(ConvertedScalar::Float(n)),
                    Err(_) => {
                        ConvertOutcome::Err(format!("Could not convert '{}' to float", value))
                    }
                },
            }
        }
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
            let norm = normalize_unicode_decimal_digits(value);
            let cleaned = norm.trim().replace(",", "").replace(".", "");
            match cleaned.parse::<i64>() {
                Ok(n) => ConvertOutcome::Ok(ConvertedScalar::Integer(n)),
                Err(_) => ConvertOutcome::Err(format!(
                    "Could not convert '{}' to number with thousands",
                    value
                )),
            }
        }
        FieldType::Scientific => {
            let norm = normalize_unicode_decimal_digits(value);
            match norm.trim().parse::<f64>() {
                Ok(n) => ConvertOutcome::Ok(ConvertedScalar::Float(n)),
                Err(_) => ConvertOutcome::Err(format!(
                    "Could not convert '{}' to scientific notation",
                    value
                )),
            }
        }
        FieldType::GeneralNumber => {
            let norm = normalize_unicode_decimal_digits(value);
            let trimmed = norm.trim();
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
            let norm = normalize_unicode_decimal_digits(value);
            let trimmed = norm.trim_end_matches('%').trim();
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
        assert_eq!(parse_integer_text(&dec, "12"), Ok(12));
        assert_eq!(parse_integer_text(&dec, "112"), Ok(12));
        assert_eq!(parse_integer_text(&dec, "-12"), Ok(-12));
        assert_eq!(parse_integer_text(&dec, "-112"), Ok(-12));
        assert_eq!(parse_integer_text(&dec, "11"), Ok(11));
        assert_eq!(parse_integer_text(&dec, "111"), Ok(11));
        assert_eq!(parse_integer_text(&dec, "10x12"), Ok(18));

        let hex = bounded_fill_spec('a', Some(2), Some(2), 'x');
        assert_eq!(parse_integer_text(&hex, "af"), Ok(175));
        assert_eq!(parse_integer_text(&hex, "aaf"), Ok(175));
        assert_eq!(parse_integer_text(&hex, "aa"), Ok(170));
        assert_eq!(parse_integer_text(&hex, "0xaf"), Ok(175));
        assert_eq!(parse_integer_text(&hex, "a0xaf"), Ok(175));
        assert_eq!(parse_integer_text(&hex, "-af"), Ok(-175));

        let width_only = bounded_fill_spec('1', Some(2), None, 'd');
        assert_eq!(parse_integer_text(&width_only, "1"), Ok(1));
        assert_eq!(parse_integer_text(&width_only, "11"), Ok(1));
    }
}
