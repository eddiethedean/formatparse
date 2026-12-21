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
    let digit = match (spec.zero_pad, spec.original_type_char) {
        (false, Some('x' | 'X')) => HEX_DIGIT,
        (false, Some('o')) => OCTAL_DIGIT,
        (false, Some('b')) => BINARY_DIGIT,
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
            digits.clone()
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
                if let Some((lo, hi)) = width_precision {
                    // Both width and precision: bounded digit count (formatparse#82 / parse#107).
                    format!("{sign}{padding}{DECIMAL_DIGIT}{{{lo},{hi}}}")
                } else if let Some(width) = spec.width {
                    // Zero-padded: if width is specified, match 1 to width digits
                    // This allows unpadded values (e.g., '9' for {c:02d}) but rejects values exceeding width
                    format!("{sign}{padding}{DECIMAL_DIGIT}{{1,{width}}}")
                } else {
                    format!("{sign}{padding}{DECIMAL_DIGIT}+")
                }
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

            // For floats, precision affects how we match
            // Width is mainly for formatting, but we need to handle it in parsing
            // When width is specified, there may be leading/trailing spaces
            let inner = if let Some(prec) = spec.precision {
                // Precision specified — digits after the decimal when a decimal point appears.
                // For prec == 0, str.format often emits no '.' (e.g. "{:02.0f}" → "20"); accept
                // integer-looking text as well as "12." / ".5" forms (issue #84 / parse#159).
                if prec == 0 {
                    let width_prefix = if spec.width.is_some() { r"\s*" } else { "" };
                    format!(
                        r"{}{}(?:\d+(?:\.0*)?|\d*\.\d{{{}}}|\.\d{{{}}})(?:[eE][+-]?\d+)?",
                        width_prefix, sign, prec, prec
                    )
                } else if spec.width.is_some() {
                    // Width specified - allow optional leading spaces
                    format!(
                        r"\s*{}(?:\d*\.\d{{{}}}|\.\d{{{}}})(?:[eE][+-]?\d+)?",
                        sign, prec, prec
                    )
                } else {
                    format!(
                        r"{}(?:\d*\.\d{{{}}}|\.\d{{{}}})(?:[eE][+-]?\d+)?",
                        sign, prec, prec
                    )
                }
            } else {
                // Float must have a decimal point (not just an integer)
                // Allow: 12.34, .34, 12., or scientific notation with decimal
                format!(r"{}(?:\d+\.\d+|\.\d+|\d+\.)(?:[eE][+-]?\d+)?", sign)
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
