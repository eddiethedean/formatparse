//! Regex patterns for numeric field types.

use super::helpers::{int_width_precision_bounds, wrap_field_lookbehind};
use super::OffsetSuffixField;
use crate::types::definitions::{FieldSpec, FieldType};
use regex;

const DECIMAL_DIGIT: &str = "[0-9]";
const HEX_DIGIT: &str = "[0-9a-fA-F]";
const OCTAL_DIGIT: &str = "[0-7]";
const BINARY_DIGIT: &str = "[01]";

fn bounded_integer_body(type_char: Option<char>, lo: usize, hi: usize) -> String {
    let hex = format!("{HEX_DIGIT}{{{lo},{hi}}}");
    let oct = format!("{OCTAL_DIGIT}{{{lo},{hi}}}");
    let bin = format!("{BINARY_DIGIT}{{{lo},{hi}}}");
    let dec = format!("{DECIMAL_DIGIT}{{{lo},{hi}}}");
    match type_char {
        Some('x' | 'X') => format!("(?:0[xX]{hex}|{hex})"),
        Some('o') => format!("(?:0[oO]{oct}|{oct})"),
        Some('b') => format!("(?:0[bB]{bin}|{bin})"),
        // Decimal fields also accept radix prefixes and leading whitespace (#81).
        _ => format!(r"(?:0[xX]{hex}|0[oO]{oct}|0[bB]{bin}|[ \t]*{dec})"),
    }
}

fn numeric_sign(sign: Option<char>) -> &'static str {
    match sign {
        Some('+') => r"\+?",
        Some('-') => "-?",
        Some(' ') => "[- ]?",
        _ => r"[+-]?",
    }
}

/// Digits of a zero-padded integer. `count` is a regex quantifier such as `{1,4}`.
fn zero_padded_body(type_char: Option<char>, count: &str) -> String {
    match type_char {
        Some('x' | 'X') => format!("(?:0[xX])?{HEX_DIGIT}{count}"),
        Some('o') => format!("(?:0[oO])?{OCTAL_DIGIT}{count}"),
        Some('b') => format!("(?:0[bB])?{BINARY_DIGIT}{count}"),
        _ => format!("{DECIMAL_DIGIT}{count}"),
    }
}

/// With `=` alignment, padding goes between the optional sign and the digits.
fn integer_padding(spec: &FieldSpec) -> String {
    match (spec.alignment, spec.fill) {
        (Some('='), Some(fill)) => format!("{}*", regex::escape(&fill.to_string())),
        _ => String::new(),
    }
}

/// Provide the bounded integer forms that can follow an offset.
pub(super) fn bounded_offset_suffix(spec: &FieldSpec) -> Option<OffsetSuffixField> {
    let (lower, upper) = int_width_precision_bounds(spec.width, spec.precision, spec.zero_pad)
        .or_else(|| spec.width.filter(|_| spec.zero_pad).map(|width| (1, width)))?;
    if lower == 0 || lower > upper {
        return None;
    }
    let digit = match spec.original_type_char {
        Some('x' | 'X') => HEX_DIGIT,
        Some('o') => OCTAL_DIGIT,
        Some('b') => BINARY_DIGIT,
        _ => DECIMAL_DIGIT,
    };
    let padding = integer_padding(spec);
    let digits = format!("{digit}{{{lower},{upper}}}");
    let (prefix, lookbehind, suffix) = crate::rewrite_field_fragments_for_engine_anchor(
        spec.regex_lookbehind.as_deref().unwrap_or(""),
        spec.regex_lookahead.as_deref().unwrap_or(""),
    );
    let with_lookaround = |body: String| format!("{prefix}{lookbehind}{body}{suffix}");
    let after_complete_offset = (!spec.zero_pad || spec.sign.is_some()).then(|| {
        let body = if spec.zero_pad {
            zero_padded_body(spec.original_type_char, &format!("{{{lower},{upper}}}"))
        } else {
            bounded_integer_body(spec.original_type_char, lower, upper)
        };
        with_lookaround(format!("{}{padding}{body}", numeric_sign(spec.sign)))
    });
    Some(OffsetSuffixField {
        // A sign specifier needs the full grammar after a complete offset.
        bare: spec
            .sign
            .is_none()
            .then(|| with_lookaround(format!("{padding}{digits}"))),
        after_complete_offset,
        ..OffsetSuffixField::default()
    })
}

pub(crate) fn pattern(spec: &FieldSpec) -> String {
    match &spec.field_type {
        FieldType::Integer => {
            let sign = numeric_sign(spec.sign);
            let padding = integer_padding(spec);

            let width_precision =
                int_width_precision_bounds(spec.width, spec.precision, spec.zero_pad);

            let base_pattern = if spec.zero_pad {
                let count = if let Some((lo, hi)) = width_precision {
                    // Both width and precision: bounded digit count (formatparse#82 / parse#107).
                    format!("{{{lo},{hi}}}")
                } else if let Some(width) = spec.width {
                    // Zero-padded: if width is specified, match 1 to width digits
                    // This allows unpadded values (e.g., '9' for {c:02d}) but rejects values exceeding width
                    format!("{{1,{width}}}")
                } else {
                    "+".to_string()
                };
                let digits = zero_padded_body(spec.original_type_char, &count);
                format!("{sign}{padding}{digits}")
            } else if let Some((lo, hi)) = width_precision {
                let digits = bounded_integer_body(spec.original_type_char, lo, hi);
                format!("{sign}{padding}{digits}")
            } else {
                // Check original type to determine what digits to match
                match spec.original_type_char {
                    Some('x') | Some('X') => {
                        // Hex: match hex digits with or without 0x prefix
                        format!("{sign}{padding}(?:0[xX]{HEX_DIGIT}+|{HEX_DIGIT}+)")
                    }
                    Some('o') => {
                        // Octal: match octal digits with or without 0o prefix
                        format!("{sign}{padding}(?:0[oO]{OCTAL_DIGIT}+|{OCTAL_DIGIT}+)")
                    }
                    Some('b') => {
                        // Binary: match binary digits with or without 0b prefix
                        format!("{sign}{padding}(?:0[bB]{BINARY_DIGIT}+|{BINARY_DIGIT}+)")
                    }
                    _ => {
                        // Decimal: optional leading whitespace before digits (parse#133 / #81)
                        // so values like "    0" match like str.format padding, without widening
                        // the 0x/0o/0b branches.
                        format!(
                            r"{sign}{padding}(?:0[xX]{HEX_DIGIT}+|0[oO]{OCTAL_DIGIT}+|0[bB]{BINARY_DIGIT}+|[ \t]*{DECIMAL_DIGIT}+)"
                        )
                    }
                }
            };

            wrap_field_lookbehind(spec, base_pattern)
        }
        FieldType::Float => {
            let decimal = spec.original_type_char == Some('F');
            // A formatting sign flag never excludes a negative input.
            let sign = "[-+ ]?";
            let digits = match spec.precision {
                // Zero precision also accepts integer output from str.format (#84).
                Some(0) => r"\d+(?:\.0*)?".to_string(),
                // parse accepts every supplied decimal digit even with a formatting precision.
                Some(prec) if !decimal => format!(r"\d*\.\d{{{prec}}}"),
                _ => r"(?:\d+\.\d+|\.\d+|\d+\.)".to_string(),
            };
            let number = format!(r"(?:{digits}(?:[eE][+-]?\d+)?|nan|NAN|inf|INF)");
            let inner = if let Some((align, fill)) = spec.decimal_padding() {
                let pad = format!("{}*", regex::escape(&fill.to_string()));
                match align {
                    '<' => format!("{sign}{number}{pad}"),
                    '^' => format!("{pad}{sign}{number}{pad}"),
                    '=' => format!("{sign}{pad}{number}"),
                    _ => format!("{pad}{sign}{number}"),
                }
            } else {
                let pad = match (spec.width, spec.precision) {
                    (Some(_), Some(_)) => r"\s*",
                    (Some(_), _) if decimal => " *",
                    _ => "",
                };
                format!("{pad}{sign}{number}")
            };
            wrap_field_lookbehind(spec, inner)
        }
        FieldType::Letters => r"[a-zA-Z]+".to_string(),
        FieldType::Word => r"\w+".to_string(),
        FieldType::NonLetters => r"[^a-zA-Z]+".to_string(),
        FieldType::NonWhitespace => r"\S+".to_string(),
        FieldType::NonDigits => r"[^0-9]+".to_string(),
        FieldType::NumberWithThousands => {
            let sign = spec
                .sign
                .as_ref()
                .map(|s| match s {
                    '+' => r"\+?",
                    '-' => "-?",
                    ' ' => r"[- ]?",
                    _ => r"[+-]?", // Default: allow optional + or -
                })
                .unwrap_or(r"[+-]?"); // Default: allow optional + or -
                                      // Match numbers with thousands separators (comma or dot)
                                      // Pattern: either number with valid thousands separators (1,234,567 or 1.234.567)
                                      // or plain number without separators
                                      // The regex matches the pattern, validation happens in conversion
            format!(r"{}(?:\d{{1,3}}(?:[.,]\d{{3}})*|\d+)", sign)
        }
        FieldType::Scientific => {
            // Scientific notation: matches floats with e/E exponent, or nan/inf
            // Pattern matches original parse library exactly: \d*\.\d+[eE][-+]?\d+|nan|NAN|[-+]?inf|[-+]?INF
            let sign = spec
                .sign
                .as_ref()
                .map(|s| match s {
                    '+' => r"\+?",
                    '-' => "-?",
                    ' ' => r"[- ]?",
                    _ => "-?",
                })
                .unwrap_or("-?");
            // Sign applies to numeric part; nan/inf have their own optional signs in the pattern
            format!(r"{}\d*\.\d+[eE][-+]?\d+|nan|NAN|[-+]?inf|[-+]?INF", sign)
        }
        FieldType::GeneralNumber => {
            let sign = spec
                .sign
                .as_ref()
                .map(|s| match s {
                    '+' => r"\+?",
                    '-' => "-?",
                    ' ' => r"[- ]?",
                    _ => "-?",
                })
                .unwrap_or("-?");
            // General number: can be int or float or scientific, or nan/inf
            format!(
                r"{}(?:\d+\.\d+|\.\d+|\d+\.|\d+)(?:[eE][+-]?\d+)?|nan|NAN|[-+]?inf|[-+]?INF",
                sign
            )
        }
        FieldType::Percentage => {
            let sign = spec
                .sign
                .as_ref()
                .map(|s| match s {
                    '+' => r"\+?",
                    '-' => "-?",
                    ' ' => r"[- ]?",
                    _ => "-?",
                })
                .unwrap_or("-?");
            // Percentage: number followed by %
            format!(r"{}(?:\d+\.\d+|\.\d+|\d+)%", sign)
        }
        _ => unreachable!("pattern() called with wrong field type"),
    }
}
