//! Regex patterns for numeric field types.

use super::helpers::{int_width_precision_bounds, wrap_field_lookbehind};
use super::OffsetSuffixField;
use crate::types::definitions::{FieldSpec, FieldType};
use regex;

const DECIMAL_DIGIT: &str = "[0-9]";
// ASCII digits only, and a group must not end in the middle of a run of digits.
const GROUPED_DECIMAL: &str = r"(?:[0-9]{1,3}(?:,[0-9]{3})+(?![0-9])|[0-9]+)";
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

/// The `+` flag prints either sign. Keep accepting unsigned input as well.
fn numeric_sign(spec: &FieldSpec) -> &'static str {
    match (&spec.field_type, spec.sign) {
        // Fixed-point fields accept a leading space with any sign flag.
        (FieldType::Float, _) => "[-+ ]?",
        (_, Some(' ')) => "[- ]?",
        (_, Some('-')) => "-?",
        (FieldType::Scientific | FieldType::GeneralNumber | FieldType::Percentage, None) => "-?",
        _ => "[+-]?",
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

/// Scientific and general formats always allow signed infinity. Only the
/// explicit plus flag also permits a sign on NaN.
fn scientific_or_general(spec: &FieldSpec, number: &str) -> String {
    let sign = numeric_sign(spec);
    let special = if spec.sign == Some('+') {
        r"[-+]?(?:nan|NAN|inf|INF)"
    } else {
        r"nan|NAN|[-+]?(?:inf|INF)"
    };
    format!(r"{sign}{number}|{special}")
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
    // Zero-padded radix fields need it too, for their optional `0x`, `0o` or `0b` prefix.
    let radix = matches!(spec.original_type_char, Some('x' | 'X' | 'o' | 'b'));
    let after_complete_offset = (!spec.zero_pad || spec.sign.is_some() || radix).then(|| {
        let body = if spec.zero_pad {
            zero_padded_body(spec.original_type_char, &format!("{{{lower},{upper}}}"))
        } else {
            bounded_integer_body(spec.original_type_char, lower, upper)
        };
        with_lookaround(format!("{}{padding}{body}", numeric_sign(spec)))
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
            let sign = numeric_sign(spec);
            let padding = integer_padding(spec);

            let width_precision =
                int_width_precision_bounds(spec.width, spec.precision, spec.zero_pad);

            let base_pattern = if spec.zero_pad {
                let count = if let Some((lo, hi)) = width_precision {
                    // Both width and precision: bounded digit count (formatparse#82 / parse#107).
                    format!("{{{lo},{hi}}}")
                } else if let Some(width) = spec.width.filter(|&w| w > 0) {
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
                        // Decimal: accept leading whitespace before the sign for default
                        // right-aligned width fields (issue #307), plus between sign and
                        // digits (parse#133 / #81), without widening 0x/0o/0b branches.
                        let leading = if spec.width.is_some()
                            && spec.alignment.is_none()
                            && spec.fill.is_none()
                        {
                            r"[ \t]*"
                        } else {
                            ""
                        };
                        let dec = if spec.grouping {
                            GROUPED_DECIMAL
                        } else {
                            "[0-9]+"
                        };
                        format!(
                            r"{leading}{sign}{padding}(?:0[xX]{HEX_DIGIT}+|0[oO]{OCTAL_DIGIT}+|0[bB]{BINARY_DIGIT}+|[ \t]*{dec})"
                        )
                    }
                }
            };

            wrap_field_lookbehind(spec, base_pattern)
        }
        FieldType::Float => {
            let decimal = spec.original_type_char == Some('F');
            let sign = numeric_sign(spec);
            let int_digits = if spec.grouping {
                GROUPED_DECIMAL
            } else {
                r"\d+"
            };
            let digits = match spec.precision {
                // Zero precision also accepts integer output from str.format (#84).
                Some(0) => format!(r"{int_digits}(?:\.0*)?"),
                // parse accepts every supplied decimal digit even with a formatting precision.
                Some(prec) if !decimal => {
                    let opt_int = if spec.grouping {
                        r"(?:[0-9]{1,3}(?:,[0-9]{3})+(?![0-9])|[0-9]*)"
                    } else {
                        r"\d*"
                    };
                    format!(r"{opt_int}\.\d{{{prec}}}")
                }
                _ => format!(r"(?:{int_digits}\.\d+|\.\d+|{int_digits}\.)"),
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
            let sign = numeric_sign(spec);
            // Require a separator so scans don't stop after three plain digits.
            format!(r"{sign}(?:\d{{1,3}}(?:[.,]\d{{3}})+|\d+)")
        }
        FieldType::Scientific => scientific_or_general(spec, r"(?:\d*\.\d+|\d+\.?)[eE][-+]?\d+"),
        FieldType::GeneralNumber => {
            scientific_or_general(spec, r"(?:\d+\.\d+|\.\d+|\d+\.|\d+)(?:[eE][+-]?\d+)?")
        }
        FieldType::Percentage => {
            let sign = numeric_sign(spec);
            format!(r"{sign}(?:\d+\.\d+|\.\d+|\d+\.?)%")
        }
        _ => unreachable!("pattern() called with wrong field type"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::pattern::parse_format_spec;
    use fancy_regex::Regex;

    fn spec_for(fmt: &str) -> FieldSpec {
        let mut spec = FieldSpec::new();
        parse_format_spec(fmt, &mut spec).expect("valid format spec");
        spec
    }

    #[test]
    fn comma_flag_is_recorded_on_field_spec() {
        assert!(spec_for(",d").grouping);
        assert!(spec_for(",.2f").grouping);
        assert!(spec_for(",.2F").grouping);
        assert!(!spec_for("d").grouping);
        assert!(!spec_for(".2f").grouping);
    }

    #[test]
    fn grouped_integer_matches_whole_value_and_rejects_bad_groups() {
        let pat = pattern(&spec_for(",d"));
        let full = Regex::new(&format!("^{pat}$")).unwrap();
        let scan = Regex::new(&pat).unwrap();

        for text in ["1,234", "-1,234", "1,234,567", "123", "1234"] {
            assert!(
                full.is_match(text).unwrap(),
                "expected full match for {text}"
            );
        }
        assert!(!full.is_match("1,23").unwrap());
        assert!(!full.is_match("1234,567").unwrap());

        let matches: Vec<&str> = scan
            .find_iter("1,234")
            .map(|m| m.unwrap().as_str())
            .collect();
        assert_eq!(matches, vec!["1,234"]);
    }

    #[test]
    fn grouped_float_and_decimal_match_whole_value() {
        for fmt in [",.2f", ",.2F"] {
            let pat = pattern(&spec_for(fmt));
            let full = Regex::new(&format!("^{pat}$")).unwrap();
            let scan = Regex::new(&pat).unwrap();

            for text in ["1,234.50", "-1,234,567.89", "123.45", "1234.50"] {
                assert!(
                    full.is_match(text).unwrap(),
                    "expected full match for {text} with {fmt}"
                );
            }
            assert!(!full.is_match("1,23.50").unwrap());

            let matches: Vec<&str> = scan
                .find_iter("1,234.50")
                .map(|m| m.unwrap().as_str())
                .collect();
            assert_eq!(matches, vec!["1,234.50"]);
        }

        let pat0 = pattern(&spec_for(",.0f"));
        let full0 = Regex::new(&format!("^{pat0}$")).unwrap();
        assert!(full0.is_match("1,234").unwrap());
        assert!(full0.is_match("1,234.0").unwrap());
    }

    #[test]
    fn grouped_integer_ignores_non_ascii_digits_and_mid_run_groups() {
        let pat = pattern(&spec_for(",d"));
        let scan = Regex::new(&pat).unwrap();
        let matches: Vec<&str> = scan
            .find_iter("1,2345")
            .map(|m| m.unwrap().as_str())
            .collect();
        assert_eq!(matches, vec!["1", "2345"]);
        assert!(!scan.is_match("\u{661}\u{662}\u{663}").unwrap());
    }
}
