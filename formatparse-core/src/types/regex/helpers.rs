use crate::types::definitions::FieldSpec;
use regex;

/// When [`FieldSpec::width`] and [`FieldSpec::precision`] are both set on integer fields
/// (`d` / `i` / `x` / `X` / `o` / `b`), the significant digit run uses a bounded repetition
/// `{min_digits,max_digits}` (inclusive).
pub(crate) fn int_width_precision_bounds(
    width: Option<usize>,
    precision: Option<usize>,
    zero_pad: bool,
) -> Option<(usize, usize)> {
    let w = width?;
    let p = precision?;
    if p == 0 {
        return None;
    }
    let w = w.max(1);
    if w <= p {
        Some((w, p))
    } else if zero_pad {
        None
    } else {
        Some((p, p))
    }
}

/// Minimum number of significant digits required by the integer regex for `spec`.
///
/// Used when stripping `=` alignment fill characters so required digits that happen
/// to equal the fill character are never removed.
pub fn integer_min_digits(spec: &FieldSpec) -> usize {
    int_width_precision_bounds(spec.width, spec.precision, spec.zero_pad)
        .map_or(1, |(lo, _)| lo.max(1))
}

/// Convert strftime format string to regex pattern
pub fn strftime_to_regex(format_str: &str) -> String {
    strftime_pattern(format_str).0
}

/// The boolean records whether every numeric run has a finite width.
/// Month and weekday names may be arbitrarily long but contain no digits.
pub(super) fn strftime_pattern(format_str: &str) -> (String, bool) {
    strftime_pattern_with_locale(format_str, &std::collections::HashMap::new())
}

pub(crate) fn strftime_pattern_with_locale(
    format_str: &str,
    locale: &std::collections::HashMap<char, String>,
) -> (String, bool) {
    let mut bounded_digits = true;
    let mut regex_parts = Vec::new();
    let mut chars = format_str.chars().peekable();

    while let Some(ch) = chars.next() {
        if ch == '%' {
            if let Some(next_ch) = chars.next() {
                let regex_part = match next_ch {
                    'Y' | 'G' => r"\d{4}",
                    'V' => r"(?:5[0-3]|[1-4]\d|0?[1-9])",
                    'u' => r"[1-7]",
                    'y' => r"\d{2}",
                    'm' => r"\d{1,2}",
                    'd' => r"\d{1,2}",
                    'H' | 'I' => r"\d{1,2}",
                    'p' => match locale.get(&'p') {
                        Some(p) => {
                            bounded_digits = false;
                            p.as_str()
                        }
                        None => r"(?i:[ap]m)",
                    },
                    'f' => r"\d{1,6}",
                    // strptime accepts Z or a signed offset with optional seconds.
                    'z' => {
                        r"(?:Z|[+-]\d{2}(?:\d{2}(?:\d{2}(?:\.\d{1,6})?)?|:\d{2}(?::\d{2}(?:\.\d{1,6})?)?))"
                    }
                    'M' => r"\d{1,2}",
                    'S' => r"\d{1,2}",
                    'b' | 'h' => match locale.get(&'b') {
                        Some(p) => {
                            bounded_digits = false;
                            p.as_str()
                        }
                        None => r"[A-Za-z]{3}",
                    },
                    'B' => match locale.get(&'B') {
                        Some(p) => {
                            bounded_digits = false;
                            p.as_str()
                        }
                        None => r"[A-Za-z]+",
                    },
                    'a' => match locale.get(&'a') {
                        Some(p) => {
                            bounded_digits = false;
                            p.as_str()
                        }
                        None => r"[A-Za-z]{3}",
                    },
                    'A' => match locale.get(&'A') {
                        Some(p) => {
                            bounded_digits = false;
                            p.as_str()
                        }
                        None => r"[A-Za-z]+",
                    },
                    'w' => r"\d",
                    'j' => r"\d{1,3}",
                    'U' | 'W' => r"\d{2}",
                    'c' | 'x' | 'X' | 'Z' => {
                        bounded_digits = false;
                        locale.get(&next_ch).map_or(r".+", String::as_str)
                    }
                    '%' => "%",
                    _ => {
                        bounded_digits = false;
                        ".+?"
                    }
                };
                regex_parts.push(regex_part.to_string());
            }
        } else {
            regex_parts.push(regex::escape(&ch.to_string()));
        }
    }

    (regex_parts.join(""), bounded_digits)
}

/// Prefix the field body with optional zero-width lookbehind (issue #9).
#[inline]
pub(crate) fn wrap_field_lookbehind(spec: &FieldSpec, core: String) -> String {
    format!("{}{}", spec.regex_lookbehind.as_deref().unwrap_or(""), core)
}

/// Character class for one unit of width/precision in normal string fields (`s` / `{}`).
pub(crate) const STRING_WIDTH_PRECISION_CHAR: &str =
    concat!("[^", "\r", "\n", "\u{000B}", "\u{000C}", "\u{0085}", "\u{2028}", "\u{2029}", "]");
