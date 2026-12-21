//! Regex patterns for datetime fragment field types.

use super::helpers::strftime_to_regex;
use super::{OffsetBoundary, OffsetSuffixPart};
use crate::types::definitions::{FieldSpec, FieldType};
use fancy_regex::Expr;
use std::sync::LazyLock;

const OFFSET_END: &str = r"(?![.:]?\d)";
const DECIMAL_END: &str = r"(?![xX][0-9a-fA-F]|[oO][0-7]|[bB][01]|[eE][+-]?\d)";

pub(crate) fn offset_end_guard(marker_distance: usize) -> String {
    format!("(?(-{marker_distance}){DECIMAL_END}{OFFSET_END})")
}

/// Recover a terminal global datetime in a raw regex subpattern, including
/// copies wrapped in noncapturing groups. Match both the generated text and
/// its place in the regex tree before substituting a contextual boundary.
pub(crate) fn embedded_global_datetime(regex: &str) -> Option<(&str, &str)> {
    static STRICT: LazyLock<(String, Expr)> = LazyLock::new(|| {
        let regex = global_datetime_pattern(&OffsetBoundary::Strict);
        let expr = Expr::parse_tree(&regex)
            .expect("the global datetime fragment is a valid regex")
            .expr;
        (regex, expr)
    });
    let (strict, datetime) = &*STRICT;
    let start = regex.rfind(strict)?;
    let end = start + strict.len();
    let after = &regex[end..];
    if !after.chars().all(|ch| ch == ')') {
        return None;
    }
    let tree = Expr::parse_tree(regex).ok()?;
    let mut terminal = &tree.expr;
    while terminal != datetime {
        terminal = match terminal {
            Expr::Group(body) => body,
            Expr::Concat(parts) => parts.last()?,
            _ => return None,
        };
    }
    Some((&regex[..start], after))
}

fn offset_suffix_assertion(
    fields: &[OffsetSuffixPart],
    literal: Option<&str>,
    complete_offset: bool,
    following_field: bool,
) -> Option<String> {
    let mut prefix = String::new();
    let mut endings = Vec::new();
    let mut relative_group = 0;
    // A double negative lookahead discards captures set by subroutine calls.
    let assertion = |endings: Vec<String>| {
        (!endings.is_empty()).then(|| format!("(?!(?!{}))", endings.join("|")))
    };
    for part in fields {
        if matches!(part, OffsetSuffixPart::OptionalWhitespace) {
            prefix.push_str(r"\s*");
            continue;
        }
        relative_group += 1;
        let OffsetSuffixPart::Field(field) = part else {
            continue;
        };
        let body = if complete_offset {
            field.after_complete_offset.as_ref().or(field.bare.as_ref())
        } else {
            field.bare.as_ref()
        };
        if let Some(before_capture) = &field.subroutine_prefix {
            prefix.push_str(&format!(r"{before_capture}\g<+{relative_group}>"));
        } else if let Some(body) = body {
            prefix.push_str(body);
        } else {
            return assertion(endings);
        }
        relative_group += field.captures;
        if field.explicit_delimiter {
            endings.push(prefix.clone());
        } else {
            endings.push(format!("{prefix}{DECIMAL_END}{OFFSET_END}"));
        }
    }
    if let Some(literal) = literal {
        endings.push(format!("{prefix}{literal}"));
    } else if complete_offset && following_field && !endings.is_empty() {
        // The next field can consume a suffix that resembles a continuation of
        // the number, such as a float starting with a decimal point.
        endings.push(prefix);
    }
    assertion(endings)
}

pub(crate) fn global_datetime_pattern(offset_boundary: &OffsetBoundary) -> String {
    // Global format: 21/11/2011 10:21:36 AM +1000 or 21-Nov-2011 10:21:36 AM +1:00
    // Following literals and bounded fields can consume digits immediately after the offset.
    // Otherwise reject partial offsets in +10000, +100:00 or +1:00.5.
    let mut pattern = r"\d{1,2}[-/](?:\d{1,2}|Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec|January|February|March|April|June|July|August|September|October|November|December)[-/]\d{4}(?:\s+\d{1,2}:\d{2}(?::\d{2})?(?:\s+[AP]M)?(?:\s+[+-](?:".to_string();
    const OFFSET: &str = r"\d{1,2}:?[0-5][0-9]";
    match offset_boundary {
        OffsetBoundary::End | OffsetBoundary::Strict => {
            pattern.push_str(&format!("{OFFSET}{OFFSET_END}"));
        }
        OffsetBoundary::Literal(_) => pattern.push_str(OFFSET),
        // The terminal guard checks the actual match after the suffix
        // has consumed its input. The empty capture marks the branch
        // that needed a field to delimit the timezone.
        OffsetBoundary::BoundedFields { .. } if offset_boundary.end_marker_distance().is_some() => {
            pattern.push_str(&format!("{OFFSET}(?:{OFFSET_END}|())"));
        }
        OffsetBoundary::BoundedFields {
            fields,
            literal,
            following_field,
            ..
        } => {
            let literal = literal.as_deref();
            let bare_end = offset_suffix_assertion(fields, literal, false, false).map_or_else(
                || OFFSET_END.to_string(),
                |bare| format!("(?:{OFFSET_END}|{bare})"),
            );
            let has_full_field = fields.iter().any(|part| {
                matches!(part, OffsetSuffixPart::Field(field) if field.after_complete_offset.is_some())
            });
            let full_end = if *following_field || has_full_field {
                offset_suffix_assertion(fields, literal, true, *following_field)
            } else {
                None
            };
            // The greedy hour prefers a valid four-digit compact offset.
            // Both compact lengths can use the full bounded field grammar.
            if let Some(full_end) = full_end {
                pattern.push_str(&format!("{OFFSET}(?:{bare_end}|{full_end})"));
            } else {
                pattern.push_str(&format!("{OFFSET}{bare_end}"));
            }
        }
    }
    pattern.push_str("))?)?");
    pattern
}

pub(crate) fn pattern(spec: &FieldSpec, offset_boundary: OffsetBoundary) -> String {
    match &spec.field_type {
        FieldType::DateTimeISO => {
            // ISO 8601 format: YYYY-MM-DD, YYYY-MM-DDTHH:MM, YYYY-MM-DDTHH:MM:SS, etc.
            // Supports various separators and timezone formats (with optional space before timezone)
            r"\d{4}-\d{2}-\d{2}(?:[T ]\d{2}:\d{2}(?::\d{2}(?:\.\d+)?)?)?(?:\s*[Zz]|\s*[+-]\d{2}:?\d{2}|\s*[+-]\d{4})?".to_string()
        }
        FieldType::DateTimeRFC2822 => {
            // RFC2822: Mon, 21 Nov 2011 10:21:36 +1000 or +10:00 (optional weekday)
            r"(?:(?:Mon|Tue|Wed|Thu|Fri|Sat|Sun),\s+)?\d{1,2}\s+(?:Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec)\s+\d{4}\s+\d{2}:\d{2}:\d{2}\s+[+-]\d{2}:?\d{2,4}".to_string()
        }
        FieldType::DateTimeGlobal => global_datetime_pattern(&offset_boundary),
        FieldType::DateTimeUS => {
            // US format: 11/21/2011 10:21:36 AM +1000 or 11-Nov-2011 10:21:36 AM +1000 or Nov-21-2011 10:21:36 AM +1000
            r"(?:\d{1,2}|Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec|January|February|March|April|June|July|August|September|October|November|December)[-/]\d{1,2}[-/]\d{4}(?:\s+\d{1,2}:\d{2}(?::\d{2})?(?:\s+[AP]M)?(?:\s+[+-]\d{2}:?\d{2,4})?)?".to_string()
        }
        FieldType::DateTimeCtime => {
            // ctime format: Mon Nov 21 10:21:36 2011
            r"(?:Mon|Tue|Wed|Thu|Fri|Sat|Sun)\s+(?:Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec)\s+\d{1,2}\s+\d{2}:\d{2}:\d{2}\s+\d{4}".to_string()
        }
        FieldType::DateTimeHTTP => {
            // HTTP log format: 21/Nov/2011:00:07:11 +0000
            r"\d{2}/[A-Za-z]{3}/\d{4}:\d{2}:\d{2}:\d{2}\s+[+-]\d{2}:?\d{2,4}".to_string()
        }
        FieldType::DateTimeTime => {
            // Time format: 10:21:36 PM -5:30
            r"\d{1,2}:\d{2}(?::\d{2})?(?:\s+[AP]M)?(?:\s+[+-]\d{1,2}:?\d{2,4})?".to_string()
        }
        FieldType::DateTimeSystem => {
            // Linux system log format: Nov 21 10:21:36
            r"[A-Za-z]{3}\s+\d{1,2}\s+\d{2}:\d{2}:\d{2}".to_string()
        }
        FieldType::DateTimeStrftime => {
            // Convert strftime format to regex pattern
            if let Some(ref fmt) = spec.strftime_format {
                strftime_to_regex(fmt)
            } else {
                r".+?".to_string()
            }
        }
        _ => unreachable!("pattern() called with wrong field type"),
    }
}
