use super::helpers::STRING_WIDTH_PRECISION_CHAR;
use super::strftime_to_regex;
use crate::types::definitions::{FieldSpec, FieldType};
use fancy_regex::Regex;
use std::collections::HashMap;

#[test]
fn test_strftime_to_regex_year() {
    assert_eq!(strftime_to_regex("%Y"), r"\d{4}");
    assert_eq!(strftime_to_regex("%y"), r"\d{2}");
}

#[test]
fn test_strftime_to_regex_date() {
    assert_eq!(strftime_to_regex("%m"), r"\d{1,2}");
    assert_eq!(strftime_to_regex("%d"), r"\d{1,2}");
}

#[test]
fn test_strftime_to_regex_month_names() {
    assert_eq!(strftime_to_regex("%b"), r"[A-Za-z]{3}");
    assert_eq!(strftime_to_regex("%B"), r"[A-Za-z]+");
    assert_eq!(strftime_to_regex("%h"), r"[A-Za-z]{3}");
}

#[test]
fn test_strftime_to_regex_weekday() {
    assert_eq!(strftime_to_regex("%a"), r"[A-Za-z]{3}");
    assert_eq!(strftime_to_regex("%A"), r"[A-Za-z]+");
    assert_eq!(strftime_to_regex("%w"), r"\d");
}

#[test]
fn test_strftime_to_regex_literal() {
    assert_eq!(strftime_to_regex("%%"), "%");
}

#[test]
fn test_strftime_to_regex_complex() {
    let result = strftime_to_regex("%Y-%m-%d");
    assert!(result.contains(r"\d{4}"));
    assert!(result.contains(r"\d{1,2}"));
    // Should escape the dashes
    assert!(result.contains(r"\-"));
}

#[test]
fn test_strftime_to_regex_unknown() {
    let result = strftime_to_regex("%q");
    assert_eq!(result, ".+?");
    let zone = strftime_to_regex("%Z");
    assert_eq!(zone, ".+");
}

#[test]
fn test_strftime_pattern_with_locale_names() {
    let locale = HashMap::from([
        ('B', r"(?i:(?:märz|juni))".to_string()),
        ('b', r"(?i:(?:mars|févr\.|janv\.))".to_string()),
        ('a', r"(?i:(?:sam\.|lun\.))".to_string()),
        ('A', r"(?i:(?:土曜日|日曜日))".to_string()),
        ('p', r"(?i:(?:午前|午後))".to_string()),
    ]);

    let (de_month, bounded) = super::strftime_pattern_with_locale("%Y-%B-%d", &locale);
    assert!(!bounded);
    let de_re = Regex::new(&format!(r"\A{de_month}\z")).unwrap();
    assert!(de_re.is_match("2024-März-02").unwrap());
    assert!(de_re.is_match("2024-märz-02").unwrap());

    let (fr_month, bounded) = super::strftime_pattern_with_locale("%Y-%b-%d", &locale);
    assert!(!bounded);
    let fr_re = Regex::new(&format!(r"\A{fr_month}\z")).unwrap();
    assert!(fr_re.is_match("2024-mars-02").unwrap());
    assert!(fr_re.is_match("2024-févr.-02").unwrap());
    assert!(fr_re.is_match("2024-janv.-02").unwrap());

    let (fr_h_month, bounded) = super::strftime_pattern_with_locale("%Y-%h-%d", &locale);
    assert!(!bounded);
    assert_eq!(fr_h_month, fr_month);

    let (fr_weekday, bounded) = super::strftime_pattern_with_locale("%Y-%m-%d %a", &locale);
    assert!(!bounded);
    let fr_wd_re = Regex::new(&format!(r"\A{fr_weekday}\z")).unwrap();
    assert!(fr_wd_re.is_match("2024-03-02 sam.").unwrap());

    let (ja_weekday, bounded) = super::strftime_pattern_with_locale("%A", &locale);
    assert!(!bounded);
    let ja_wd_re = Regex::new(&format!(r"\A{ja_weekday}\z")).unwrap();
    assert!(ja_wd_re.is_match("土曜日").unwrap());

    let (ja_meridiem, bounded) = super::strftime_pattern_with_locale("%p", &locale);
    assert!(!bounded);
    let ja_p_re = Regex::new(&format!(r"\A{ja_meridiem}\z")).unwrap();
    assert!(ja_p_re.is_match("午前").unwrap());
    assert!(ja_p_re.is_match("午後").unwrap());
}

#[test]
fn test_strftime_pattern_with_locale_empty_meridiem() {
    let locale = HashMap::from([('p', "(?i:)".to_string())]);
    let (pattern, bounded) = super::strftime_pattern_with_locale("%H:%M %p", &locale);
    assert!(!bounded);
    let re = Regex::new(&format!(r"\A{pattern}\z")).unwrap();
    assert!(re.is_match("10:30 ").unwrap());
}

#[test]
fn test_field_spec_indent_block_matches_multiline_regex() {
    let mut ml = FieldSpec::new();
    ml.field_type = FieldType::Multiline;
    ml.width = Some(3);
    let mut blk = FieldSpec::new();
    blk.field_type = FieldType::IndentBlock;
    blk.width = Some(3);
    let custom = HashMap::new();
    assert_eq!(
        ml.to_regex_pattern(&custom, None, false),
        blk.to_regex_pattern(&custom, None, false)
    );
}

#[test]
fn test_field_spec_string_default() {
    let spec = FieldSpec::new();
    let pattern = spec.to_regex_pattern(&HashMap::new(), None, false);
    assert_eq!(pattern, r".+?");
}

#[test]
fn test_field_spec_string_delimited_allows_empty_capture() {
    let spec = FieldSpec::new();
    let pattern = spec.to_regex_pattern(&HashMap::new(), None, true);
    assert_eq!(pattern, r".*?");
}

#[test]
fn test_field_spec_multiline_with_width() {
    let mut spec = FieldSpec::new();
    spec.field_type = FieldType::Multiline;
    spec.width = Some(3);
    let pattern = spec.to_regex_pattern(&HashMap::new(), None, false);
    assert_eq!(pattern, r"[\s\S]{3,}");
}

#[test]
fn test_field_spec_multiline_with_width_exact_next_field() {
    let mut spec = FieldSpec::new();
    spec.field_type = FieldType::Multiline;
    spec.width = Some(4);
    let pattern = spec.to_regex_pattern(&HashMap::new(), Some(false), false);
    assert_eq!(pattern, r"[\s\S]{4}");
}

#[test]
fn test_field_spec_multiline_align_right() {
    let mut spec = FieldSpec::new();
    spec.field_type = FieldType::Multiline;
    spec.alignment = Some('>');
    let pattern = spec.to_regex_pattern(&HashMap::new(), None, false);
    assert_eq!(pattern, r" *([\s\S]+?)");
}

#[test]
fn test_field_spec_multiline_precision_left_fill() {
    let mut spec = FieldSpec::new();
    spec.field_type = FieldType::Multiline;
    spec.precision = Some(3);
    spec.alignment = Some('<');
    spec.fill = Some('.');
    let pattern = spec.to_regex_pattern(&HashMap::new(), None, false);
    assert_eq!(pattern, r"[\s\S]{3}(?:\.*)");
}

#[test]
fn test_field_spec_string_with_precision() {
    let mut spec = FieldSpec::new();
    spec.precision = Some(5);
    let pattern = spec.to_regex_pattern(&HashMap::new(), None, false);
    let mut expected = STRING_WIDTH_PRECISION_CHAR.to_string();
    expected.push_str("{5}");
    assert_eq!(pattern, expected);
}

#[test]
fn test_field_spec_string_with_width() {
    let mut spec = FieldSpec::new();
    spec.width = Some(10);
    let pattern = spec.to_regex_pattern(&HashMap::new(), None, false);
    let mut expected = STRING_WIDTH_PRECISION_CHAR.to_string();
    expected.push_str("{10,}");
    assert_eq!(pattern, expected);
}

#[test]
fn test_field_spec_string_with_width_next_greedy() {
    let mut spec = FieldSpec::new();
    spec.width = Some(10);
    // When next field is greedy, use greedy pattern
    let pattern = spec.to_regex_pattern(&HashMap::new(), Some(true), false);
    let mut expected = STRING_WIDTH_PRECISION_CHAR.to_string();
    expected.push_str("{10,}");
    assert_eq!(pattern, expected);
}

#[test]
fn test_field_spec_string_with_width_next_non_greedy() {
    let mut spec = FieldSpec::new();
    spec.width = Some(10);
    // When next field is non-greedy (like {}), use exact width
    let pattern = spec.to_regex_pattern(&HashMap::new(), Some(false), false);
    let mut expected = STRING_WIDTH_PRECISION_CHAR.to_string();
    expected.push_str("{10}");
    assert_eq!(pattern, expected);
}

#[test]
fn test_string_precision_under_dotall_rejects_line_separator_in_run() {
    use regex::Regex;
    let mut spec = FieldSpec::new();
    spec.precision = Some(4);
    let p = spec.to_regex_pattern(&HashMap::new(), None, false);
    let re = Regex::new(&format!(r"(?s)^{}$", p)).unwrap();
    assert!(re.is_match("abcd"));
    assert!(!re.is_match("abc\u{2028}"));
    assert!(!re.is_match("abc\u{2029}"));
    assert!(!re.is_match("abc\u{0085}"));
    assert!(!re.is_match("ab\u{000B}c"));
}

#[test]
fn test_field_spec_string_with_alignment_left() {
    let mut spec = FieldSpec::new();
    spec.alignment = Some('<');
    let pattern = spec.to_regex_pattern(&HashMap::new(), None, false);
    assert!(pattern.contains(r"([^\{\}\s]+"));
}

#[test]
fn test_field_spec_string_with_alignment_right() {
    let mut spec = FieldSpec::new();
    spec.alignment = Some('>');
    let pattern = spec.to_regex_pattern(&HashMap::new(), None, false);
    assert_eq!(pattern, r" *(.+?)");
}

#[test]
fn test_field_spec_string_with_alignment_center() {
    let mut spec = FieldSpec::new();
    spec.alignment = Some('^');
    let pattern = spec.to_regex_pattern(&HashMap::new(), None, false);
    assert!(pattern.contains(r"([^\{\}\s]+"));
}

#[test]
fn test_field_spec_string_with_precision_and_alignment() {
    let mut spec = FieldSpec::new();
    spec.precision = Some(5);
    spec.alignment = Some('<');
    spec.fill = Some('x');
    let pattern = spec.to_regex_pattern(&HashMap::new(), None, false);
    let mut expected = STRING_WIDTH_PRECISION_CHAR.to_string();
    expected.push_str("{5}");
    assert!(pattern.contains(&expected));
    assert!(pattern.contains("x*"));
}

#[test]
fn test_field_spec_string_width_eq_precision_omits_optional_fill() {
    // Issue #97: width == precision is an exact-width cell; optional fill after `{prec}`
    // would greedily consume characters that belong to a following literal.
    let mut spec = FieldSpec::new();
    spec.precision = Some(5);
    spec.width = Some(5);
    spec.alignment = Some('<');
    let mut expected = STRING_WIDTH_PRECISION_CHAR.to_string();
    expected.push_str("{5}");
    let pattern = spec.to_regex_pattern(&HashMap::new(), None, false);
    assert_eq!(pattern, expected);

    let mut spec_r = FieldSpec::new();
    spec_r.precision = Some(5);
    spec_r.width = Some(5);
    spec_r.alignment = Some('>');
    assert_eq!(
        spec_r.to_regex_pattern(&HashMap::new(), None, false),
        expected
    );

    let mut spec_c = FieldSpec::new();
    spec_c.precision = Some(5);
    spec_c.width = Some(5);
    spec_c.alignment = Some('^');
    assert_eq!(
        spec_c.to_regex_pattern(&HashMap::new(), None, false),
        expected
    );
}

#[test]
fn test_field_spec_integer() {
    let mut spec = FieldSpec::new();
    spec.field_type = FieldType::Integer;
    let pattern = spec.to_regex_pattern(&HashMap::new(), None, false);
    assert!(pattern.contains(r"[+-]?"));
    assert!(pattern.contains(r"\s*[0-9]+") || pattern.contains(r"[0-9]+"));
}

#[test]
fn test_field_spec_integer_decimal_leading_whitespace_before_digits() {
    let mut spec = FieldSpec::new();
    spec.field_type = FieldType::Integer;
    let p = spec.to_regex_pattern(&HashMap::new(), None, false);
    let re = Regex::new(&format!("^{}$", p)).unwrap();
    assert!(re.is_match("    0").unwrap());
    assert!(re.is_match("  42").unwrap());
}

#[test]
fn test_field_spec_integer_with_zero_pad() {
    let mut spec = FieldSpec::new();
    spec.field_type = FieldType::Integer;
    spec.zero_pad = true;
    spec.width = Some(5);
    let pattern = spec.to_regex_pattern(&HashMap::new(), None, false);
    assert!(pattern.contains("[0-9]{1,5}"));
}

#[test]
fn test_field_spec_integer_hex() {
    let mut spec = FieldSpec::new();
    spec.field_type = FieldType::Integer;
    spec.original_type_char = Some('x');
    let pattern = spec.to_regex_pattern(&HashMap::new(), None, false);
    assert!(pattern.contains("0[xX]"));
    assert!(pattern.contains("[0-9a-fA-F]+"));
}

#[test]
fn test_field_spec_integer_octal() {
    let mut spec = FieldSpec::new();
    spec.field_type = FieldType::Integer;
    spec.original_type_char = Some('o');
    let pattern = spec.to_regex_pattern(&HashMap::new(), None, false);
    assert!(pattern.contains("0[oO]"));
    assert!(pattern.contains("[0-7]+"));
}

#[test]
fn test_field_spec_integer_binary() {
    let mut spec = FieldSpec::new();
    spec.field_type = FieldType::Integer;
    spec.original_type_char = Some('b');
    let pattern = spec.to_regex_pattern(&HashMap::new(), None, false);
    assert!(pattern.contains("0[bB]"));
    assert!(pattern.contains("[01]+"));
}

#[test]
fn test_field_spec_float() {
    let mut spec = FieldSpec::new();
    spec.field_type = FieldType::Float;
    let pattern = spec.to_regex_pattern(&HashMap::new(), None, false);
    assert!(pattern.contains(r"[+-]?"));
    assert!(pattern.contains(r"\d+\.\d+"));
}

#[test]
fn test_field_spec_float_with_precision() {
    let mut spec = FieldSpec::new();
    spec.field_type = FieldType::Float;
    spec.precision = Some(2);
    let pattern = spec.to_regex_pattern(&HashMap::new(), None, false);
    assert!(pattern.contains(r"\.\d{2}"));
}

#[test]
fn test_field_spec_float_precision_zero_accepts_integer_like_text() {
    let mut spec = FieldSpec::new();
    spec.field_type = FieldType::Float;
    spec.precision = Some(0);
    spec.width = Some(2);
    let p = spec.to_regex_pattern(&HashMap::new(), None, false);
    let re = Regex::new(&format!("^{}$", p)).unwrap();
    assert!(re.is_match("20").unwrap());
    assert!(re.is_match(" 20").unwrap());
    assert!(re.is_match("20.000").unwrap());
}

#[test]
fn test_field_spec_boolean() {
    let mut spec = FieldSpec::new();
    spec.field_type = FieldType::Boolean;
    let pattern = spec.to_regex_pattern(&HashMap::new(), None, false);
    assert!(pattern.contains("true"));
    assert!(pattern.contains("false"));
    assert!(pattern.contains("1"));
    assert!(pattern.contains("0"));
}

#[test]
fn test_field_spec_letters() {
    let mut spec = FieldSpec::new();
    spec.field_type = FieldType::Letters;
    let pattern = spec.to_regex_pattern(&HashMap::new(), None, false);
    assert_eq!(pattern, r"[a-zA-Z]+");
}

#[test]
fn test_field_spec_word() {
    let mut spec = FieldSpec::new();
    spec.field_type = FieldType::Word;
    let pattern = spec.to_regex_pattern(&HashMap::new(), None, false);
    assert_eq!(pattern, r"\w+");
}

#[test]
fn test_field_spec_datetime_iso() {
    let mut spec = FieldSpec::new();
    spec.field_type = FieldType::DateTimeISO;
    let pattern = spec.to_regex_pattern(&HashMap::new(), None, false);
    assert!(pattern.contains(r"\d{4}-\d{2}-\d{2}"));
}

#[test]
fn test_datetime_iso_scan_boundaries_and_z_suffix() {
    let mut spec = FieldSpec::new();
    spec.field_type = FieldType::DateTimeISO;
    let regex = Regex::new(&spec.to_regex_pattern(&HashMap::new(), None, false)).unwrap();

    let matches = |text: &str| -> Vec<(usize, usize, String)> {
        regex
            .find_iter(text)
            .map(|m| {
                let m = m.unwrap();
                (m.start(), m.end(), m.as_str().to_string())
            })
            .collect()
    };

    // Issue #319 cases: date-only and timestamp followed by prose or date range.
    assert_eq!(matches("2024-01-01"), vec![(0, 10, "2024-01-01".into())]);
    assert_eq!(
        matches("2024-01-01 Zone A"),
        vec![(0, 10, "2024-01-01".into())]
    );
    assert_eq!(
        matches("2024-01-01 -2024-01-31"),
        vec![(0, 10, "2024-01-01".into()), (12, 22, "2024-01-31".into()),]
    );
    assert_eq!(
        matches("2024-01-01T13:00:00 Zone A"),
        vec![(0, 19, "2024-01-01T13:00:00".into())]
    );

    // Controls: attached UTC marker and spaced numeric offset.
    assert_eq!(
        matches("2024-01-01T13:00:00Z"),
        vec![(0, 20, "2024-01-01T13:00:00Z".into())]
    );
    assert_eq!(
        matches("2024-01-01T13:00:00 +00:00"),
        vec![(0, 26, "2024-01-01T13:00:00 +00:00".into())]
    );

    // UTC marker followed by underscore or digit must remain attached.
    assert_eq!(
        matches("2024-01-01T13:00:00Z_backup"),
        vec![(0, 20, "2024-01-01T13:00:00Z".into())]
    );
    assert_eq!(
        matches("2024-01-01T13:00:00Z5"),
        vec![(0, 20, "2024-01-01T13:00:00Z".into())]
    );
    assert_eq!(
        matches("backup_2024-01-01T13:00:00Z_db.tar"),
        vec![(7, 27, "2024-01-01T13:00:00Z".into())]
    );
}

#[test]
fn test_global_datetime_offset_in_substring() {
    let mut spec = FieldSpec::new();
    spec.field_type = FieldType::DateTimeGlobal;
    let pattern = spec.to_regex_pattern(&HashMap::new(), None, false);
    let regex = Regex::new(&pattern).unwrap();
    let stamp = "20/1/1972 10:21:36 AM";
    for zone in [
        "+10000", "+100:00", "-0530:45", "-05300", "+1:000", "+10:000",
    ] {
        let text = format!("on {stamp} {zone} end");
        assert_eq!(regex.find(&text).unwrap().unwrap().as_str(), stamp);
    }
    for zone in ["+1000", "+100", "-5:30"] {
        let expected = format!("{stamp} {zone}");
        let text = format!("on {expected}, end");
        assert_eq!(regex.find(&text).unwrap().unwrap().as_str(), expected);
    }
}

#[test]
fn test_global_datetime_before_digit_literal() {
    let (pattern, ..) =
        crate::parser::pattern::parse_pattern("{dt:tg}42", &HashMap::new(), true, 0).unwrap();
    let regex = Regex::new(&pattern).unwrap();
    let stamp = "20/1/1972 10:21:36 AM +01:00";
    let text = format!("{stamp}42");
    let captures = regex.captures(&text).unwrap().unwrap();
    assert_eq!(captures.name("dt").unwrap().as_str(), stamp);
}

#[test]
fn test_global_datetime_before_numeric_field() {
    let (pattern, ..) =
        crate::parser::pattern::parse_pattern("{dt:tg}{id:2.2d}", &HashMap::new(), true, 0)
            .unwrap();
    let regex = Regex::new(&pattern).unwrap();
    let stamp = "20/1/1972 10:21:36 AM +01:00";
    let text = format!("{stamp}42");
    let captures = regex.captures(&text).unwrap().unwrap();
    assert_eq!(captures.name("dt").unwrap().as_str(), stamp);
    assert_eq!(captures.name("id").unwrap().as_str(), "42");
}

#[test]
fn test_copied_fixed_width_child_keeps_captures_and_checks_parent_end() {
    let (_, child, ..) = crate::parse_pattern("{:tg}{:2.2d}", &HashMap::new(), true, 0).unwrap();
    let custom = HashMap::from([("Child".to_string(), child)]);
    let (_, search, ..) = crate::parse_pattern("{:Child}{:2.2d}", &custom, false, 0).unwrap();
    let regex = Regex::new(&search).unwrap();
    let stamp = "20/1/1972 10:21:36 AM +01:00";
    let text = format!("{stamp}4257");
    let captures = regex.captures(&text).unwrap().unwrap();
    assert_eq!(captures.get(1).unwrap().as_str(), format!("{stamp}42"));
    assert_eq!(captures.get(2).unwrap().as_str(), stamp);
    assert_eq!(captures.get(3).unwrap().as_str(), "42");
    assert_eq!(
        captures.get(regex.captures_len() - 1).unwrap().as_str(),
        "57"
    );
    assert!(!regex.is_match(&format!("{text}.5")).unwrap());
    assert!(!regex.is_match(&format!("{text}1")).unwrap());
}

#[test]
fn test_global_datetime_preserves_public_positional_capture_indices() {
    let custom = HashMap::from([("Code".to_string(), "(?=42)[0-9]{2,4}".to_string())]);
    let (pattern, ..) = crate::parse_pattern("{:tg}{:Code}", &custom, true, 0).unwrap();
    let regex = Regex::new(&pattern).unwrap();
    let stamp = "20/1/1972 10:21:36 AM +01:00";
    let text = format!("{stamp}4243");
    let captures = regex.captures(&text).unwrap().unwrap();
    assert_eq!(captures.get(1).unwrap().as_str(), stamp);
    assert_eq!(captures.get(2).unwrap().as_str(), "4243");
}

#[test]
fn test_global_datetime_public_search_checks_the_actual_lazy_capture_end() {
    let custom = HashMap::from([(
        "Code".to_string(),
        r"(?P<digit>[0-9]{1,2}?)\k<digit>".to_string(),
    )]);
    let (_, search, ..) = crate::parse_pattern("{:tg}{:Code}", &custom, false, 0).unwrap();
    let regex = Regex::new(&search).unwrap();
    let stamp = "20/1/1972 10:21:36 AM +01:00";
    let text = format!("{stamp}4444");
    let captures = regex.captures(&text).unwrap().unwrap();
    assert_eq!(captures.get(0).unwrap().as_str(), text);
    assert_eq!(captures.get(1).unwrap().as_str(), stamp);
    assert_eq!(captures.get(2).unwrap().as_str(), "4444");
    let captures = regex.captures("20/1/19724444").unwrap().unwrap();
    assert_eq!(captures.get(2).unwrap().as_str(), "44");
}

#[test]
fn test_field_spec_datetime_strftime() {
    let mut spec = FieldSpec::new();
    spec.field_type = FieldType::DateTimeStrftime;
    spec.strftime_format = Some("%Y-%m-%d".to_string());
    let pattern = spec.to_regex_pattern(&HashMap::new(), None, false);
    assert!(pattern.contains(r"\d{4}"));
    assert!(pattern.contains(r"\d{1,2}"));
}

#[test]
fn test_field_spec_custom_type() {
    let mut spec = FieldSpec::new();
    spec.field_type = FieldType::Custom("MyType".to_string());
    let mut custom_patterns = HashMap::new();
    custom_patterns.insert("MyType".to_string(), r"\d+".to_string());
    let pattern = spec.to_regex_pattern(&custom_patterns, None, false);
    assert_eq!(pattern, r"\d+");
}

#[test]
fn test_field_spec_custom_type_no_pattern() {
    let mut spec = FieldSpec::new();
    spec.field_type = FieldType::Custom("MyType".to_string());
    let pattern = spec.to_regex_pattern(&HashMap::new(), None, false);
    // Should default to non-whitespace
    assert_eq!(pattern, r"\S+");
}

#[test]
fn test_field_spec_braced_content_placeholder_regex() {
    let mut spec = FieldSpec::new();
    spec.field_type = FieldType::BracedContent;
    let pattern = spec.to_regex_pattern(&HashMap::new(), None, false);
    assert_eq!(pattern, r".*?");
}

#[test]
fn test_field_spec_integer_sign_plus() {
    let mut spec = FieldSpec::new();
    spec.field_type = FieldType::Integer;
    spec.sign = Some('+');
    let pattern = spec.to_regex_pattern(&HashMap::new(), None, false);
    let regex = Regex::new(&format!("^{pattern}$")).unwrap();
    for text in ["-10", "+10", "10"] {
        assert!(regex.is_match(text).unwrap(), "{text}");
    }
}

#[test]
fn test_field_spec_integer_sign_space() {
    let mut spec = FieldSpec::new();
    spec.field_type = FieldType::Integer;
    spec.sign = Some(' ');
    let pattern = spec.to_regex_pattern(&HashMap::new(), None, false);
    assert!(pattern.contains(r"[- ]?"));
}

#[test]
fn test_field_spec_integer_fill_equals_alignment() {
    let mut spec = FieldSpec::new();
    spec.field_type = FieldType::Integer;
    spec.fill = Some('x');
    spec.alignment = Some('=');
    let pattern = spec.to_regex_pattern(&HashMap::new(), None, false);
    // Should have fill pattern between sign and digits
    assert!(pattern.contains("x*"));
}

#[test]
fn test_field_spec_integer_decimal_width_and_precision_bounded() {
    let mut spec = FieldSpec::new();
    spec.field_type = FieldType::Integer;
    spec.width = Some(2);
    spec.precision = Some(2);
    let pattern = spec.to_regex_pattern(&HashMap::new(), None, false);
    assert!(pattern.contains(r"[0-9]{2,2}"), "pattern: {}", pattern);
    let re = Regex::new(&format!("^{}$", pattern)).unwrap();
    assert!(re.is_match("99").unwrap());
    assert!(!re.is_match("999").unwrap());
}

#[test]
fn test_field_spec_integer_hex_width_and_precision_bounded() {
    let mut spec = FieldSpec::new();
    spec.field_type = FieldType::Integer;
    spec.original_type_char = Some('x');
    spec.width = Some(2);
    spec.precision = Some(2);
    let pattern = spec.to_regex_pattern(&HashMap::new(), None, false);
    assert!(
        pattern.contains(r"[0-9a-fA-F]{2,2}"),
        "pattern: {}",
        pattern
    );
}

#[test]
fn test_field_spec_integer_width_gt_precision_nonzero_pad_degenerates() {
    let mut spec = FieldSpec::new();
    spec.field_type = FieldType::Integer;
    spec.width = Some(5);
    spec.precision = Some(2);
    let pattern = spec.to_regex_pattern(&HashMap::new(), None, false);
    assert!(pattern.contains(r"[0-9]{2,2}"), "pattern: {}", pattern);
}

#[test]
fn test_field_spec_integer_width_gt_precision_zero_pad_uses_width_only() {
    let mut spec = FieldSpec::new();
    spec.field_type = FieldType::Integer;
    spec.zero_pad = true;
    spec.width = Some(30);
    spec.precision = Some(2);
    let pattern = spec.to_regex_pattern(&HashMap::new(), None, false);
    assert!(pattern.contains("[0-9]{1,30}"), "pattern: {}", pattern);
}

#[test]
fn test_field_spec_integer_decimal_width_2_precision_5() {
    let mut spec = FieldSpec::new();
    spec.field_type = FieldType::Integer;
    spec.width = Some(2);
    spec.precision = Some(5);
    let pattern = spec.to_regex_pattern(&HashMap::new(), None, false);
    assert!(pattern.contains(r"[0-9]{2,5}"), "pattern: {}", pattern);
}

#[test]
fn test_field_spec_integer_zero_width_or_precision_bounds() {
    let custom = HashMap::new();
    for (pattern_str, letters) in [
        ("{x:2.0d}", "abc"),
        ("{x:00.2d}", "abc"),
        ("{x:2.0x}", "zzz"),
    ] {
        let (full, search, ..) =
            crate::parser::pattern::parse_pattern(pattern_str, &custom, false, 0).unwrap();
        let full_re = Regex::new(&full).unwrap();
        let search_re = Regex::new(&search).unwrap();

        assert!(
            !full_re.is_match("").unwrap(),
            "{pattern_str} matched empty"
        );
        assert!(!full_re.is_match("+").unwrap(), "{pattern_str} matched '+'");
        assert!(!full_re.is_match("-").unwrap(), "{pattern_str} matched '-'");
        assert_eq!(
            search_re.find_iter(letters).count(),
            0,
            "{pattern_str} matched letters in {letters:?}"
        );
    }

    // Zero-padded zero width with positive precision preserves the upper bound.
    let (full, ..) = crate::parser::pattern::parse_pattern("{x:00.2d}", &custom, false, 0).unwrap();
    let re = Regex::new(&full).unwrap();
    assert!(re.is_match("7").unwrap());
    assert!(re.is_match("42").unwrap());
    assert!(!re.is_match("123").unwrap());

    // Zero precision with non-zero-padded width accepts any number of digits.
    let (full, ..) = crate::parser::pattern::parse_pattern("{x:2.0d}", &custom, false, 0).unwrap();
    let re = Regex::new(&full).unwrap();
    assert!(re.is_match("7").unwrap());
    assert!(re.is_match("12345").unwrap());
}

#[test]
fn test_right_aligned_width_gt_precision_rejects_fill_in_content_branch() {
    // Issue #317 + PR #331 review: full-width fill branch must require non-fill
    // content characters so over-padded inputs do not match blank or truncated values.
    let (_, search_s, ..) = crate::parse_pattern("{x:>5.2s}", &HashMap::new(), false, 0).unwrap();
    let re_s = Regex::new(&search_s).unwrap();

    // Exact padded cell matches full cell
    let m = re_s.captures("   AB").unwrap().unwrap();
    assert_eq!(m.name("x").unwrap().as_str(), "   AB");

    // Over-padded input: full-width branch must not match 5 spaces at (0, 5)
    let m = re_s.captures("      AB").unwrap().unwrap();
    let cap = m.name("x").unwrap().as_str();
    assert_eq!(
        cap.trim_start_matches(' '),
        if cap == "  " { "" } else { "AB" },
        "must not capture 5-space blank cell at (0, 5), got {cap:?}"
    );
    assert_ne!(cap, "     ");

    // Simulate findall scan with validation (all-fill allowed only when len == width)
    let scan_values = |re: &Regex, text: &str, fill: char, width: usize| -> Vec<String> {
        let mut out = Vec::new();
        let mut pos = 0;
        while let Some(m) = re.captures_from_pos(text, pos).unwrap() {
            let full = m.get(0).unwrap();
            let raw = m.name("x").unwrap().as_str();
            let content = raw.trim_start_matches(fill);
            let valid = if content.is_empty() {
                raw.chars().count() == width
            } else {
                !raw.ends_with(fill) && content.chars().count() <= 2 && raw.chars().count() <= width
            };
            if valid {
                out.push(content.to_string());
            }
            pos = if full.end() > pos {
                full.end()
            } else {
                pos + 1
            };
        }
        out
    };

    assert_eq!(scan_values(&re_s, "   AB", ' ', 5), vec!["AB"]);
    assert_eq!(scan_values(&re_s, "      AB", ' ', 5), vec!["AB"]);
    assert_eq!(
        scan_values(&re_s, &format!("AB{}CD", " ".repeat(10)), ' ', 5),
        vec!["AB", "CD"]
    );

    // Literal prefix with exact vs over-padded input
    let (_, search_id, ..) =
        crate::parse_pattern("ID:{x:>5.2s}", &HashMap::new(), false, 0).unwrap();
    let re_id = Regex::new(&search_id).unwrap();
    assert_eq!(scan_values(&re_id, "ID:   AB", ' ', 5), vec!["AB"]);
    assert_eq!(
        scan_values(&re_id, "ID:    AB", ' ', 5),
        Vec::<String>::new()
    );

    // Custom fill character
    let (_, search_star, ..) =
        crate::parse_pattern("{x:*>5.2s}", &HashMap::new(), false, 0).unwrap();
    let re_star = Regex::new(&search_star).unwrap();
    assert_eq!(scan_values(&re_star, "***AB", '*', 5), vec!["AB"]);
    assert_eq!(scan_values(&re_star, "******AB", '*', 5), vec!["AB"]);
    assert_eq!(
        scan_values(&re_star, &format!("AB{}CD", "*".repeat(10)), '*', 5),
        vec!["AB", "CD"]
    );

    // Multiline and IndentBlock use the same non-fill guard
    let (_, search_ml, ..) = crate::parse_pattern("{x:>5.2ml}", &HashMap::new(), false, 0).unwrap();
    let re_ml = Regex::new(&search_ml).unwrap();
    assert_eq!(scan_values(&re_ml, "   AB", ' ', 5), vec!["AB"]);
    assert_eq!(scan_values(&re_ml, "      AB", ' ', 5), vec!["AB"]);
    assert_eq!(
        scan_values(&re_ml, &format!("AB{}CD", " ".repeat(10)), ' ', 5),
        vec!["AB", "CD"]
    );

    // Anchored parse still accepts shorter content and all-fill exact-width cells
    let (anchored_s, ..) = crate::parse_pattern("{x:>5.2s}", &HashMap::new(), true, 0).unwrap();
    let re_anchored = Regex::new(&anchored_s).unwrap();
    assert_eq!(
        re_anchored
            .captures("    A")
            .unwrap()
            .unwrap()
            .name("x")
            .unwrap()
            .as_str(),
        "    A"
    );
    assert_eq!(
        re_anchored
            .captures("     ")
            .unwrap()
            .unwrap()
            .name("x")
            .unwrap()
            .as_str(),
        "     "
    );
}

#[test]
fn test_integer_min_digits_respects_bounds() {
    use super::integer_min_digits;

    let mut spec = FieldSpec::new();
    spec.field_type = FieldType::Integer;
    assert_eq!(integer_min_digits(&spec), 1);

    spec.width = Some(2);
    spec.precision = Some(2);
    spec.alignment = Some('=');
    spec.fill = Some('1');
    assert_eq!(integer_min_digits(&spec), 2);

    spec.width = Some(4);
    spec.precision = Some(2);
    assert_eq!(integer_min_digits(&spec), 2);

    spec.width = Some(2);
    spec.precision = Some(5);
    assert_eq!(integer_min_digits(&spec), 2);

    spec.width = Some(2);
    spec.precision = None;
    assert_eq!(integer_min_digits(&spec), 1);

    spec.zero_pad = true;
    spec.width = Some(30);
    spec.precision = Some(2);
    assert_eq!(integer_min_digits(&spec), 1);

    spec.zero_pad = false;
    spec.width = Some(0);
    spec.precision = Some(0);
    assert_eq!(integer_min_digits(&spec), 1);
}
