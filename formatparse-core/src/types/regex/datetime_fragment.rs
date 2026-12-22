//! Regex patterns for datetime fragment field types.

use super::helpers::strftime_to_regex;
use super::{OffsetBoundary, OffsetSuffixPart};
use crate::types::definitions::{FieldSpec, FieldType};
use fancy_regex::internal::{analyze, AnalyzeContext, Info};
use fancy_regex::Expr;
use std::sync::LazyLock;

const OFFSET_END: &str = r"(?![.:]?\d)";
const DECIMAL_END: &str = r"(?![xX][0-9a-fA-F]|[oO][0-7]|[bB][01]|[eE][+-]?\d)";
const OFFSET_MARKER: &str = "(?(DEFINE)())";
const GLOBAL_OFFSET: &str = r"\d{1,2}:?[0-5][0-9]";
const GLOBAL_START: &str = r"\d{1,2}[-/](?:\d{1,2}|Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec|January|February|March|April|June|July|August|September|October|November|December)[-/]\d{4}(?:\s+\d{1,2}:\d{2}(?::\d{2})?(?:\s+[AP]M)?(?:\s+[+-](?:";

pub(crate) enum OffsetEndGuard {
    DefineMarker,
    ExistingMarker(usize),
}

impl OffsetEndGuard {
    pub(crate) fn pattern(&self) -> String {
        match self {
            // Defining the group's capture last leaves field indices intact.
            Self::DefineMarker => format!("{OFFSET_MARKER}{}", offset_end_condition(1)),
            Self::ExistingMarker(distance) => offset_end_condition(*distance),
        }
    }
}

fn offset_end_condition(distance: usize) -> String {
    format!("(?(-{distance}){DECIMAL_END}{OFFSET_END})")
}

/// Recover a terminal global datetime in a raw regex subpattern, including
/// copies wrapped in noncapturing groups. Match both the generated text and
/// its place in the regex tree before substituting a contextual boundary.
pub(crate) fn embedded_global_datetime(regex: &str) -> Option<(&str, &str, usize)> {
    static STRICT: LazyLock<String> =
        LazyLock::new(|| global_datetime_pattern(&OffsetBoundary::Strict, 0));
    let start = regex.rfind(STRICT.as_str())?;
    let end = start + STRICT.len();
    let before = &regex[..start];
    let after = &regex[end..];
    // A probe group identifies the generated fragment even when scoped flags
    // change the parsed datetime expression. Keep the caller's regex verbatim.
    let captures = terminal_probe(before, after, assertion_only, None)?;
    Some((before, after, captures))
}

/// A copied regex can already contain an end guard for its own bounded fields.
/// Keep the marker in its original slot and move the condition to the parent's
/// suffix so adjacent fields there can consume the rest of the digit run.
pub(crate) fn embedded_offset_guard(regex: &str) -> Option<(&str, &str, usize)> {
    static END_CHECK: LazyLock<String> = LazyLock::new(|| format!("{DECIMAL_END}{OFFSET_END})"));
    let (before, after, distance) = regex.rmatch_indices("(?(-").find_map(|(start, prefix)| {
        let (distance, rest) = regex[start + prefix.len()..].split_once(')')?;
        let after = rest.strip_prefix(END_CHECK.as_str())?;
        let distance = distance.parse::<usize>().ok()?.checked_sub(1)?;
        Some((&regex[..start], after, distance))
    })?;
    if !before.contains(OFFSET_MARKER) {
        return None;
    }
    let datetime_start = before.rfind(GLOBAL_START)? + GLOBAL_START.len();
    let call_prefix = format!(r"{GLOBAL_OFFSET}(?:{OFFSET_END}|\g<+");
    let (index, rest) = before[datetime_start..]
        .strip_prefix(&call_prefix)?
        .split_once('>')?;
    if index.parse::<usize>().ok()? == 0 || !rest.starts_with(")))?)?") {
        return None;
    }
    let captures = terminal_probe(before, after, assertion_or_padding, Some(distance + 1))?;
    Some((before, after, captures + distance))
}

fn terminal_probe(
    before: &str,
    after: &str,
    allowed_trailer: fn(&Info<'_>) -> bool,
    marker_distance: Option<usize>,
) -> Option<usize> {
    let mut probe = String::from("__formatparse_global_datetime");
    while before.contains(&probe) || after.contains(&probe) {
        probe.push('_');
    }
    let probed = format!("{before}(?P<{probe}>x){after}");
    let tree = Expr::parse_tree(&probed).ok()?;
    let index = tree.named_groups.get(&probe)?.single_index()?;
    if let Some(distance) = marker_distance {
        if !calls_group(&tree.expr, index.checked_sub(distance)?) {
            return None;
        }
    }
    let info = analyze(&tree, AnalyzeContext::default()).ok()?;
    let mut terminal = &info;
    while !(matches!(terminal.expr, Expr::Group(_)) && terminal.start_group() == index) {
        terminal = match terminal.expr {
            Expr::Group(_) => &terminal.children[0],
            Expr::Concat(_) => terminal
                .children
                .iter()
                .rev()
                .find(|child| !allowed_trailer(child))?,
            _ => return None,
        };
    }
    Some(info.end_group() - terminal.end_group())
}

fn calls_group(expr: &Expr, index: usize) -> bool {
    matches!(expr, Expr::SubroutineCall(group) if *group == index)
        || expr.children_iter().any(|child| calls_group(child, index))
}

// fancy-regex 0.21 can associate multiple captures with a name. Older
// releases store the capture index directly.
trait SingleIndex {
    fn single_index(&self) -> Option<usize>;
}

impl SingleIndex for usize {
    fn single_index(&self) -> Option<usize> {
        Some(*self)
    }
}

impl SingleIndex for Vec<usize> {
    fn single_index(&self) -> Option<usize> {
        let [index] = self.as_slice() else {
            return None;
        };
        Some(*index)
    }
}

fn assertion_only(info: &Info<'_>) -> bool {
    match info.expr {
        Expr::Empty | Expr::LookAround(_, _) | Expr::Assertion(_) => true,
        Expr::Group(_) | Expr::Concat(_) | Expr::Alt(_) | Expr::AtomicGroup(_) => {
            info.children.iter().all(assertion_only)
        }
        _ => false,
    }
}

fn assertion_or_padding(info: &Info<'_>) -> bool {
    match info.expr {
        Expr::Repeat { child, lo: 0, .. } => {
            matches!(&**child, Expr::Delegate { inner, .. } if inner == r"\s")
        }
        Expr::Group(_) | Expr::Concat(_) | Expr::Alt(_) | Expr::AtomicGroup(_) => {
            info.children.iter().all(assertion_or_padding)
        }
        _ => assertion_only(info),
    }
}

fn offset_suffix_assertion(
    fields: &[OffsetSuffixPart],
    literal: Option<&str>,
    complete_offset: bool,
    following_field: bool,
    trailing_captures: usize,
) -> Option<String> {
    let mut prefix = String::new();
    let mut endings = Vec::new();
    let mut relative_group = trailing_captures;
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

pub(crate) fn global_datetime_pattern(
    offset_boundary: &OffsetBoundary,
    trailing_captures: usize,
) -> String {
    // Global format: 21/11/2011 10:21:36 AM +1000 or 21-Nov-2011 10:21:36 AM +1:00
    // Following literals and bounded fields can consume digits immediately after the offset.
    // Otherwise reject partial offsets in +10000, +100:00 or +1:00.5.
    let mut pattern = format!("{GLOBAL_START}{GLOBAL_OFFSET}");
    match offset_boundary {
        OffsetBoundary::End | OffsetBoundary::Strict => {
            pattern.push_str(OFFSET_END);
        }
        OffsetBoundary::Literal(_) => {}
        OffsetBoundary::BoundedFields {
            fields,
            literal,
            following_field,
            ..
        } => {
            if let Some(distance) = offset_boundary.end_marker_distance() {
                let marker = distance + trailing_captures;
                pattern.push_str(&format!(r"(?:{OFFSET_END}|\g<+{marker}>)"));
                pattern.push_str("))?)?");
                return pattern;
            }
            let literal = literal.as_deref();
            let bare_end =
                offset_suffix_assertion(fields, literal, false, false, trailing_captures)
                    .map_or_else(
                        || OFFSET_END.to_string(),
                        |bare| format!("(?:{OFFSET_END}|{bare})"),
                    );
            let has_full_field = fields.iter().any(|part| {
                matches!(part, OffsetSuffixPart::Field(field) if field.after_complete_offset.is_some())
            });
            let full_end = if *following_field || has_full_field {
                offset_suffix_assertion(fields, literal, true, *following_field, trailing_captures)
            } else {
                None
            };
            // The greedy hour prefers a valid four-digit compact offset.
            // Both compact lengths can use the full bounded field grammar.
            if let Some(full_end) = full_end {
                pattern.push_str(&format!("(?:{bare_end}|{full_end})"));
            } else {
                pattern.push_str(&bare_end);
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
        FieldType::DateTimeGlobal => global_datetime_pattern(&offset_boundary, 0),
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
