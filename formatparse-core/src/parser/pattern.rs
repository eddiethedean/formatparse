//! Parse format patterns into regex strings and field specifications (pure Rust).

use crate::error::FormatParseError;
use crate::types::definitions::{FieldSpec, FieldType};
use crate::types::regex::{
    embedded_global_datetime, embedded_offset_guard, global_datetime_pattern, OffsetBoundary,
    OffsetEndGuard, OffsetSuffixPart,
};
use regex;
use std::collections::HashMap;
use std::sync::Arc;

/// Maximum recursive depth when compiling nested format patterns (GitHub issue #12).
pub const MAX_NESTED_FORMAT_DEPTH: usize = 10;

/// Maximum brace nesting **within** one field's format specification (safety cap).
const MAX_BRACE_DEPTH_IN_FORMAT_SPEC: i32 = 10;

/// Result tuple from [`parse_pattern`]: compiled pattern string, search regex string, field
/// specs, original and normalized field names, normalized-to-original name map, and whether
/// `""` may match when every field is a default unconstrained string.
pub type ParsedPatternParts = (
    String,
    String,
    Vec<FieldSpec>,
    Vec<Option<String>>,
    Vec<Option<String>>,
    HashMap<String, String>,
    bool,
);

/// Format and custom types belonging to a compiled parser used for composition.
#[derive(Default)]
pub struct ComposedPattern {
    pub format: String,
    pub custom_patterns: HashMap<String, String>,
    pub composed_types: HashMap<String, Arc<ComposedPattern>>,
}

impl ComposedPattern {
    pub fn compile(
        &self,
        allow_empty_delimited_default_string: bool,
    ) -> Result<ParsedPatternParts, FormatParseError> {
        self.compile_with_locale(allow_empty_delimited_default_string, &HashMap::new())
    }

    /// Compile with noncapturing locale patterns for strftime %c, %x and %X.
    pub fn compile_with_locale(
        &self,
        allow_empty_delimited_default_string: bool,
        locale: &HashMap<char, String>,
    ) -> Result<ParsedPatternParts, FormatParseError> {
        parse_pattern_at_root(
            &self.format,
            &self.custom_patterns,
            &self.composed_types,
            allow_empty_delimited_default_string,
            0,
            locale,
        )
    }
}

fn composed_child<'a>(
    spec: &FieldSpec,
    composed_types: &'a HashMap<String, Arc<ComposedPattern>>,
) -> Option<&'a ComposedPattern> {
    match &spec.field_type {
        FieldType::Custom(name) => composed_types.get(name).map(Arc::as_ref),
        _ => None,
    }
}

/// True when `s` contains at least one non-whitespace character (trim is non-empty).
fn literal_delimits_empty_field(s: &str) -> bool {
    !s.trim().is_empty()
}

/// Collect the format-spec substring after `:` until the matching `}` that closes this
/// field, honoring nested `{`…`}` and doubled `{{` / `}}` escapes (formatparse#12).
fn collect_balanced_format_spec(
    chars: &mut std::iter::Peekable<std::str::Chars>,
) -> Result<String, FormatParseError> {
    let mut out = String::new();
    let mut depth = 0i32;
    loop {
        let Some(&ch) = chars.peek() else {
            return Err(FormatParseError::PatternError(
                "Unclosed '{' in pattern: expected '}' to close the field".to_string(),
            ));
        };
        if ch == '}' && depth == 0 {
            break;
        }
        let c = chars
            .next()
            .expect("peek matched a char so next() must succeed");
        match c {
            '{' => {
                if chars.peek() == Some(&'{') {
                    chars.next();
                    out.push('{');
                    out.push('{');
                } else {
                    depth += 1;
                    if depth > MAX_BRACE_DEPTH_IN_FORMAT_SPEC {
                        return Err(FormatParseError::PatternError(
                            "Format specification has too many nested '{' (max 10)".to_string(),
                        ));
                    }
                    out.push('{');
                }
            }
            // A lone `}` closes one `{…}` nesting level inside the spec. Do **not** merge two
            // consecutive `}` into the `}}` escape here: in `{outer:{inner:d}}` the first `}`
            // closes the inner field and the second closes the outer field (formatparse#12).
            '}' => {
                depth -= 1;
                if depth < 0 {
                    return Err(FormatParseError::PatternError(
                        "Unexpected '}' in format specification".to_string(),
                    ));
                }
                out.push('}');
            }
            _ => out.push(c),
        }
    }
    Ok(out)
}

fn brace_balance_valid_for_nested_candidate(s: &str) -> bool {
    let mut depth = 0i32;
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '{' => {
                if it.peek() == Some(&'{') {
                    it.next();
                    continue;
                }
                depth += 1;
            }
            '}' => {
                depth -= 1;
                if depth < 0 {
                    return false;
                }
            }
            _ => {}
        }
    }
    depth == 0
}

/// True when `trimmed` should be compiled as a nested brace pattern (not a classic
/// ``[[fill]align]…[type]]`` format spec).
fn is_nested_format_spec_candidate(trimmed: &str) -> bool {
    if trimmed.len() < 2 {
        return false;
    }
    if !trimmed.starts_with('{') || trimmed.starts_with("{{") {
        return false;
    }
    if !trimmed.ends_with('}') {
        return false;
    }
    brace_balance_valid_for_nested_candidate(trimmed)
}

/// Strip a leading ``^`` and trailing ``$`` from an anchored full-pattern regex string.
fn strip_regex_anchors(anchored: &str) -> String {
    let s = anchored.strip_prefix('^').unwrap_or(anchored);
    let s = s.strip_suffix('$').unwrap_or(s);
    s.to_string()
}

/// After [`parse_field`], `chars` is at optional whitespace then the closing `}`.
/// Collect the literal between that `}` and the next unescaped `{` or end of pattern.
fn trailing_literal_before_next_field(mut chars: std::iter::Peekable<std::str::Chars>) -> String {
    while chars.peek().is_some_and(|c| c.is_whitespace()) {
        chars.next();
    }
    if chars.next() != Some('}') {
        return String::new();
    }
    collect_literal(&mut chars)
}

fn collect_literal(chars: &mut std::iter::Peekable<std::str::Chars>) -> String {
    let mut literal = String::new();
    while let Some(&ch) = chars.peek() {
        if ch == '{' && chars.clone().nth(1) != Some('{') {
            break;
        }
        chars.next();
        if matches!(ch, '{' | '}') && chars.peek() == Some(&ch) {
            chars.next();
        }
        literal.push(ch);
    }
    literal
}

/// Width-only strings have an exact width before a field without precision.
/// Use the same decision for the field body and the offset boundary probe.
fn following_field_is_greedy(mut chars: std::iter::Peekable<std::str::Chars>) -> Option<bool> {
    loop {
        if chars.find(|c| !c.is_whitespace()) != Some('}')
            || chars.find(|c| !c.is_whitespace()) != Some('{')
        {
            return None;
        }
        if chars.next_if_eq(&'{').is_none() {
            let mut field = chars.take_while(|&c| c != '}');
            return Some(field.any(|c| c == ':') && field.any(|c| c == '.'));
        }
    }
}

/// Returns true when the next field is a float/decimal with width and precision
/// (e.g. `{:5.1f}`, `{value:5.1F}`), whose leading padding must not be consumed
/// by a preceding greedy width-only string (issue #311).
fn following_field_is_padded_float(mut chars: std::iter::Peekable<std::str::Chars>) -> bool {
    loop {
        if chars.find(|c| !c.is_whitespace()) != Some('}')
            || chars.find(|c| !c.is_whitespace()) != Some('{')
        {
            return false;
        }
        if chars.next_if_eq(&'{').is_none() {
            let field: String = chars.take_while(|&c| c != '}').collect();
            let Some((_, spec_str)) = field.split_once(':') else {
                return false;
            };
            return spec_str.contains('.') && matches!(spec_str.chars().last(), Some('f' | 'F'));
        }
    }
}

/// Returns true when any later field in the pattern is a float/decimal with a
/// width (e.g. `{:5.1f}`, `{:12.3F}`). Only then can earlier width-only string
/// columns lose their boundaries to the float's padding (issue #311).
fn later_field_is_padded_float(mut chars: std::iter::Peekable<std::str::Chars>) -> bool {
    while let Some(c) = chars.next() {
        if c != '{' {
            continue;
        }
        if chars.next_if_eq(&'{').is_some() {
            continue;
        }
        let field: String = chars.by_ref().take_while(|&c| c != '}').collect();
        let Some((_, spec_str)) = field.split_once(':') else {
            continue;
        };
        if !matches!(spec_str.chars().last(), Some('f' | 'F')) {
            continue;
        }
        let width_part = spec_str.split('.').next().unwrap_or("");
        if width_part.chars().any(|c| c.is_ascii_digit()) {
            return true;
        }
    }
    false
}

enum OffsetSuffixEnd {
    End,
    Literal(String),
    Field,
    TrailingWhitespace,
    Other,
}

/// Walk adjacent bounded fields through nested or composed formats.
fn collect_offset_suffix(
    mut chars: std::iter::Peekable<std::str::Chars>,
    nesting_depth: usize,
    custom_patterns: &HashMap<String, String>,
    composed_types: &HashMap<String, Arc<ComposedPattern>>,
    fields: &mut Vec<OffsetSuffixPart>,
) -> Result<OffsetSuffixEnd, FormatParseError> {
    loop {
        let literal = collect_literal(&mut chars);
        if literal_delimits_empty_field(&literal) {
            return Ok(OffsetSuffixEnd::Literal(regex::escape(literal.trim_end())));
        }
        if !literal.is_empty() {
            return Ok(if chars.peek().is_none() {
                OffsetSuffixEnd::TrailingWhitespace
            } else {
                OffsetSuffixEnd::Other
            });
        }
        if chars.next().is_none() {
            return Ok(OffsetSuffixEnd::End);
        }
        let (next, _) = parse_field(&mut chars, nesting_depth)?;
        let greedy = following_field_is_greedy(chars.clone());
        if chars.next() != Some('}') {
            return Ok(OffsetSuffixEnd::Other);
        }
        // A second global date delimits the first offset at its day separator.
        // Its own offset must be checked independently against later fields.
        if matches!(next.field_type, FieldType::DateTimeGlobal) {
            return Ok(OffsetSuffixEnd::Literal(r"\d{1,2}[-/]".to_string()));
        }
        let end = if let Some(child) = composed_child(&next, composed_types) {
            fields.push(OffsetSuffixPart::EnclosingCapture);
            collect_offset_suffix(
                child.format.chars().peekable(),
                0,
                &child.custom_patterns,
                &child.composed_types,
                fields,
            )?
        } else if let Some(inner) = next.nested_subpattern.as_deref() {
            fields.push(OffsetSuffixPart::EnclosingCapture);
            collect_offset_suffix(
                inner.chars().peekable(),
                nesting_depth + 1,
                custom_patterns,
                composed_types,
                fields,
            )?
        } else if let Some(field) = next.bounded_offset_suffix(custom_patterns, greedy) {
            fields.push(OffsetSuffixPart::Field(field));
            OffsetSuffixEnd::End
        } else {
            return Ok(OffsetSuffixEnd::Field);
        };
        if matches!(end, OffsetSuffixEnd::TrailingWhitespace)
            && !chars.clone().all(char::is_whitespace)
        {
            fields.push(OffsetSuffixPart::OptionalWhitespace);
            continue;
        }
        if !matches!(end, OffsetSuffixEnd::End) {
            return Ok(end);
        }
    }
}

fn global_offset_boundary(
    mut chars: std::iter::Peekable<std::str::Chars>,
    nesting_depth: usize,
    custom_patterns: &HashMap<String, String>,
    composed_types: &HashMap<String, Arc<ComposedPattern>>,
    enclosing_boundary: &OffsetBoundary,
) -> Result<OffsetBoundary, FormatParseError> {
    if chars.next() != Some('}') {
        return Ok(OffsetBoundary::Strict);
    }
    let mut fields = Vec::new();
    let mut end = collect_offset_suffix(
        chars,
        nesting_depth,
        custom_patterns,
        composed_types,
        &mut fields,
    )?;
    if matches!(end, OffsetSuffixEnd::TrailingWhitespace)
        && matches!(
            enclosing_boundary,
            OffsetBoundary::Literal(_) | OffsetBoundary::BoundedFields { .. }
        )
    {
        fields.push(OffsetSuffixPart::OptionalWhitespace);
        end = OffsetSuffixEnd::End;
    }
    let (literal, following_field, terminal) = match end {
        OffsetSuffixEnd::Literal(literal) => (Some(literal), false, false),
        OffsetSuffixEnd::Field => (None, true, false),
        OffsetSuffixEnd::Other => (None, false, false),
        OffsetSuffixEnd::TrailingWhitespace => (
            None,
            false,
            matches!(enclosing_boundary, OffsetBoundary::End),
        ),
        OffsetSuffixEnd::End if fields.is_empty() => return Ok(enclosing_boundary.clone()),
        OffsetSuffixEnd::End => match enclosing_boundary {
            OffsetBoundary::End => (None, false, true),
            OffsetBoundary::Strict => (None, false, false),
            OffsetBoundary::Literal(literal) => (Some(literal.clone()), false, false),
            OffsetBoundary::BoundedFields {
                fields: outer,
                literal,
                following_field,
                terminal,
            } => {
                fields.extend(outer.iter().cloned());
                (literal.clone(), *following_field, *terminal)
            }
        },
    };
    Ok(
        match (fields.is_empty(), literal, following_field, terminal) {
            (true, Some(literal), _, _) => OffsetBoundary::Literal(literal),
            (true, None, false, true) => OffsetBoundary::End,
            (true, None, false, false) => OffsetBoundary::Strict,
            (_, literal, following_field, terminal) => OffsetBoundary::BoundedFields {
                fields,
                literal,
                following_field,
                terminal,
            },
        },
    )
}

/// Parse a format pattern string into regex parts, field specs, and names
/// `allow_empty_delimited_default_string`: when false, default string fields always use `.+?`
/// (used for the unanchored search regex so search/findall do not stop early).
pub fn parse_pattern(
    pattern: &str,
    custom_patterns: &HashMap<String, String>,
    allow_empty_delimited_default_string: bool,
    nesting_depth: usize,
) -> Result<ParsedPatternParts, FormatParseError> {
    parse_pattern_at_root(
        pattern,
        custom_patterns,
        &HashMap::new(),
        allow_empty_delimited_default_string,
        nesting_depth,
        &HashMap::new(),
    )
}

fn parse_pattern_at_root(
    pattern: &str,
    custom_patterns: &HashMap<String, String>,
    composed_types: &HashMap<String, Arc<ComposedPattern>>,
    allow_empty_delimited_default_string: bool,
    nesting_depth: usize,
    locale: &HashMap<char, String>,
) -> Result<ParsedPatternParts, FormatParseError> {
    parse_pattern_with_boundary(
        pattern,
        custom_patterns,
        composed_types,
        allow_empty_delimited_default_string,
        nesting_depth,
        &OffsetBoundary::End,
        &mut None,
        locale,
    )
}

#[allow(clippy::too_many_arguments)]
fn parse_pattern_with_boundary(
    pattern: &str,
    custom_patterns: &HashMap<String, String>,
    composed_types: &HashMap<String, Arc<ComposedPattern>>,
    allow_empty_delimited_default_string: bool,
    nesting_depth: usize,
    enclosing_boundary: &OffsetBoundary,
    end_guard: &mut Option<OffsetEndGuard>,
    locale: &HashMap<char, String>,
) -> Result<ParsedPatternParts, FormatParseError> {
    // Pre-allocate with estimated capacity based on pattern length
    let estimated_fields = pattern.matches('{').count();
    let mut regex_parts = Vec::with_capacity(estimated_fields * 2);
    let mut field_specs = Vec::with_capacity(estimated_fields);
    let mut field_names = Vec::with_capacity(estimated_fields); // Original names
    let mut normalized_names = Vec::with_capacity(estimated_fields); // Normalized for regex
    let mut name_mapping = HashMap::with_capacity(estimated_fields); // normalized -> original
    let mut field_name_specs = HashMap::with_capacity(estimated_fields); // repeated-name type validation
    let mut field_count: usize = 0;
    let mut chars: std::iter::Peekable<std::str::Chars> = pattern.chars().peekable();
    let mut literal = String::new();
    let mut allows_empty_default_string_match = true;

    while let Some(ch) = chars.next() {
        match ch {
            '{' => {
                // Check for escaped brace
                if chars.peek() == Some(&'{') {
                    chars.next();
                    literal.push('{');
                    continue;
                }

                let had_leading_literal = !literal.trim().is_empty();

                // Flush literal part
                let literal_had_trailing_whitespace = if !literal.is_empty() {
                    allows_empty_default_string_match = false;
                    // If literal ends with whitespace, make it flexible to allow multiple spaces
                    // But use \s+ (one or more) instead of \s* (zero or more) to ensure we consume the space
                    let has_trailing_ws = literal.trim_end() != literal;
                    let escaped = if has_trailing_ws {
                        // Literal ends with whitespace - replace trailing whitespace with \s+
                        // to allow one or more spaces (ensures we consume at least one space)
                        let trimmed = literal.trim_end();
                        let mut escaped_str = String::with_capacity(trimmed.len() + 4);
                        escaped_str.push_str(&regex::escape(trimmed));
                        escaped_str.push_str("\\s+");
                        escaped_str
                    } else {
                        regex::escape(&literal)
                    };
                    regex_parts.push(escaped);
                    literal.clear();
                    has_trailing_ws
                } else {
                    false
                };

                // Parse field specification
                let (mut spec, name) = parse_field(&mut chars, nesting_depth)?;
                // Avoid consuming leading padding belonging to a width-only string
                // or a width-padded float/decimal field (issue #311).
                // Strings are only adjusted when a padded float follows, so patterns
                // without one keep their existing separator behaviour.
                if literal_had_trailing_whitespace
                    && ((matches!(spec.field_type, FieldType::String)
                        && spec.width.is_some()
                        && spec.precision.is_none()
                        && spec.alignment.is_none()
                        && later_field_is_padded_float(chars.clone()))
                        || (matches!(spec.field_type, FieldType::Float) && spec.width.is_some()))
                {
                    if let Some(last) = regex_parts.last_mut() {
                        last.push('?');
                    }
                }
                let child = composed_child(&spec, composed_types);
                let raw_regex = match (&spec.field_type, child) {
                    (FieldType::Custom(name), None) => custom_patterns.get(name),
                    _ => None,
                };
                let raw_datetime = raw_regex.and_then(|regex| embedded_global_datetime(regex));
                let raw_guard = raw_regex
                    .filter(|_| raw_datetime.is_none())
                    .and_then(|regex| embedded_offset_guard(regex));
                let offset_boundary = if child.is_some()
                    || raw_datetime.is_some()
                    || raw_guard.is_some()
                    || matches!(
                        spec.field_type,
                        FieldType::DateTimeGlobal | FieldType::Nested
                    ) {
                    global_offset_boundary(
                        chars.clone(),
                        nesting_depth,
                        custom_patterns,
                        composed_types,
                        enclosing_boundary,
                    )?
                } else {
                    OffsetBoundary::Strict
                };

                if (matches!(spec.field_type, FieldType::DateTimeGlobal) || raw_datetime.is_some())
                    && offset_boundary.terminal_capture_distance().is_some()
                {
                    *end_guard = Some(OffsetEndGuard::DefineMarker);
                }

                let contextual_boundary = !matches!(
                    offset_boundary,
                    OffsetBoundary::Strict | OffsetBoundary::End
                );
                // A terminal composed child may own the final optional whitespace.
                // Pass the pending guard through to the field that consumes it.
                let terminal_child =
                    end_guard.is_some() && matches!(offset_boundary, OffsetBoundary::End);
                let child = child.filter(|_| contextual_boundary || terminal_child);
                spec.nested_regex_body = if let Some(child) = child {
                    let (_, child_regex, ..) = parse_pattern_with_boundary(
                        &child.format,
                        &child.custom_patterns,
                        &child.composed_types,
                        true,
                        0,
                        &offset_boundary,
                        end_guard,
                        locale,
                    )?;
                    Some(child_regex)
                } else if let Some((before, after, trailing_captures)) =
                    raw_datetime.filter(|_| contextual_boundary)
                {
                    Some(format!(
                        "{before}{}{after}",
                        global_datetime_pattern(&offset_boundary, trailing_captures)
                    ))
                } else if let Some((before, after, trailing_captures)) =
                    raw_guard.filter(|_| contextual_boundary)
                {
                    if let Some(distance) = offset_boundary.terminal_capture_distance() {
                        *end_guard =
                            Some(OffsetEndGuard::ExistingMarker(distance + trailing_captures));
                    }
                    Some(format!("{before}{after}"))
                } else if matches!(spec.field_type, FieldType::Nested) {
                    if nesting_depth >= MAX_NESTED_FORMAT_DEPTH {
                        return Err(FormatParseError::PatternError(
                            "Nested format patterns exceed max depth (10)".to_string(),
                        ));
                    }
                    let inner = spec.nested_subpattern.as_ref().ok_or_else(|| {
                        FormatParseError::PatternError(
                            "Internal error: nested field missing subpattern".to_string(),
                        )
                    })?;
                    let (inner_anchored, ..) = parse_pattern_with_boundary(
                        inner,
                        custom_patterns,
                        composed_types,
                        allow_empty_delimited_default_string,
                        nesting_depth + 1,
                        &offset_boundary,
                        end_guard,
                        locale,
                    )?;
                    Some(strip_regex_anchors(&inner_anchored))
                } else {
                    None
                };
                if !spec.is_default_unconstrained_string() {
                    allows_empty_default_string_match = false;
                }

                let trailing_literal = trailing_literal_before_next_field(chars.clone());
                let has_trailing_literal = literal_delimits_empty_field(&trailing_literal);

                let next_field_is_greedy = following_field_is_greedy(chars.clone());
                let allow_empty_delimited = allow_empty_delimited_default_string
                    && spec.is_default_unconstrained_string()
                    && (had_leading_literal || has_trailing_literal);
                let pattern = if let Some(fmt) = spec
                    .strftime_format
                    .as_deref()
                    .filter(|_| !locale.is_empty())
                {
                    crate::types::regex::strftime_pattern_with_locale(fmt, locale).0
                } else {
                    let mut p = spec.to_regex_pattern_with_context(
                        custom_patterns,
                        next_field_is_greedy,
                        allow_empty_delimited,
                        offset_boundary,
                    );
                    if matches!(spec.field_type, FieldType::String)
                        && spec.width.is_some()
                        && spec.precision.is_none()
                        && spec.alignment.is_none()
                        && following_field_is_padded_float(chars.clone())
                        && p.ends_with(",}")
                    {
                        p.push('?');
                    }
                    p
                };
                let la_raw = spec.regex_lookahead.as_deref().unwrap_or("");
                let (lb_prefix, body, la_emit) =
                    crate::rewrite_field_fragments_for_engine_anchor(&pattern, la_raw);

                field_count += 1;
                if field_count > crate::parser::MAX_FIELDS {
                    return Err(FormatParseError::PatternError(format!(
                        "Pattern has more than {} fields",
                        crate::parser::MAX_FIELDS
                    )));
                }

                // Validate repeated field names have same type
                if let Some(ref original_name) = name {
                    if let Some(existing_spec) = field_name_specs.get(original_name) {
                        if !field_specs_match_for_repeat(existing_spec, &spec) {
                            return Err(FormatParseError::RepeatedNameError(original_name.clone()));
                        }
                    } else {
                        field_name_specs.insert(original_name.clone(), spec.clone());
                    }
                }

                // Issue #15 / parse#146: `{name:brace}` — capture text inside `{`…`}` in the input
                // (non-greedy `.*?`; later pattern literals may force a later `}`). Supports empty `{}`.
                // Requires a non-numbered name.
                let group_pattern = if matches!(spec.field_type, FieldType::BracedContent) {
                    let Some(ref original_name) = name else {
                        return Err(FormatParseError::PatternError(
                            "The :brace format requires a named field (e.g. {content:brace})"
                                .to_string(),
                        ));
                    };
                    if original_name.chars().all(|c| c.is_ascii_digit()) {
                        return Err(FormatParseError::PatternError(
                            "The :brace format cannot be used with numbered fields".to_string(),
                        ));
                    }
                    let normalized =
                        normalize_field_name(original_name, &mut name_mapping, &normalized_names);
                    format!("\\{{(?P<{}>.*?)\\}}", normalized)
                } else if let Some(ref original_name) = name {
                    // Check if field name is numeric (numbered field like {0}, {1}) - these should be positional
                    let is_numeric = original_name.chars().all(|c| c.is_ascii_digit());

                    if is_numeric {
                        // Numbered fields are positional (unnamed groups), not named groups
                        format!("{}{}({}){}", lb_prefix, "", body, la_emit)
                    } else {
                        // Normalize name: replace hyphens/dots with underscores, handle collisions
                        let normalized = normalize_field_name(
                            original_name,
                            &mut name_mapping,
                            &normalized_names,
                        );
                        format!("{}{}(?P<{}>{}){}", lb_prefix, "", normalized, body, la_emit)
                    }
                } else {
                    format!("{}{}({}){}", lb_prefix, "", body, la_emit)
                };

                regex_parts.push(group_pattern);

                // Handle name normalization for regex groups
                if let Some(ref original_name) = name {
                    // Check if field name is numeric (numbered field like {0}, {1}) - these should be positional
                    let is_numeric = original_name.chars().all(|c| c.is_ascii_digit());

                    if is_numeric {
                        field_names.push(None); // Store as None (positional)
                        normalized_names.push(None);
                    } else {
                        let normalized = normalize_field_name(
                            original_name,
                            &mut name_mapping,
                            &normalized_names,
                        );
                        field_names.push(Some(original_name.clone())); // Store original
                        normalized_names.push(Some(normalized.clone())); // Store normalized
                        name_mapping.insert(normalized, original_name.clone()); // Map normalized -> original
                    }
                } else {
                    field_names.push(None);
                    normalized_names.push(None);
                }
                field_specs.push(spec);

                // Expect closing brace
                if chars.next() != Some('}') {
                    return Err(FormatParseError::PatternError(
                        "Expected '}' after field specification".to_string(),
                    ));
                }
            }
            '}' => {
                // Check for escaped brace
                if chars.peek() == Some(&'}') {
                    chars.next();
                    literal.push('}');
                    continue;
                }
                literal.push('}');
            }
            _ => {
                literal.push(ch);
            }
        }
    }

    // Emit the guard once, at the innermost terminal format, before any
    // trailing whitespace can consume the separator before another number.
    if matches!(enclosing_boundary, OffsetBoundary::End) {
        if let Some(guard) = end_guard.take() {
            regex_parts.push(guard.pattern());
        }
    }

    // Flush remaining literal
    if !literal.is_empty() {
        allows_empty_default_string_match = false;
        // If literal ends with whitespace, make it flexible to allow multiple spaces
        let escaped = if literal.trim_end() != literal {
            // Literal ends with whitespace - replace trailing whitespace with \s*
            // to allow zero or more spaces (maintains compatibility with exact matches)
            let trimmed = literal.trim_end();
            format!("{}\\s*", regex::escape(trimmed))
        } else {
            regex::escape(&literal)
        };
        regex_parts.push(escaped);
    }

    let regex_str = regex_parts.join("");
    let regex_str_with_anchors = format!("^{}$", regex_str);
    Ok((
        regex_str_with_anchors,
        regex_str,
        field_specs,
        field_names,
        normalized_names,
        name_mapping,
        allows_empty_default_string_match,
    ))
}

/// Normalize field name for use inside `(?P<name>...)` capture groups.
///
/// Hyphens and dots become underscores (legacy parse compatibility). Dict-style paths use
/// `[` / `]` (`person[name]`); only `[` maps to `_`, and closing `]` is omitted so we do not
/// add a trailing separator (e.g. `hello[world]` → `hello_world`). `[` / `]` are not valid
/// in Rust/fancy-regex capture group identifiers.
pub fn normalize_field_name(
    name: &str,
    _name_mapping: &mut HashMap<String, String>,
    existing_normalized: &[Option<String>],
) -> String {
    let mut base_normalized = String::with_capacity(name.len());
    for c in name.chars() {
        match c {
            '-' | '.' | '[' => base_normalized.push('_'),
            ']' => {}
            _ => base_normalized.push(c),
        }
    }

    // Check for collisions with existing normalized names
    let mut normalized = base_normalized.clone();

    // Find the position of the first underscore to insert additional underscores there
    let underscore_pos = normalized.find('_');

    // Check if this exact normalized name already exists
    let mut collision_count = 0;
    while existing_normalized
        .iter()
        .any(|n| n.as_ref().map(|s| s == &normalized).unwrap_or(false))
    {
        collision_count += 1;
        // Insert additional underscores at the first underscore position
        // For "a_b", collisions become "a__b", "a___b", etc.
        if let Some(pos) = underscore_pos {
            let before = &base_normalized[..pos];
            let after = &base_normalized[pos + 1..];
            // Total underscores = 1 (base) + collision_count
            normalized = format!("{}{}{}", before, "_".repeat(1 + collision_count), after);
        } else {
            // No underscore found, append underscores (shouldn't happen in practice)
            normalized = format!("{}{}", base_normalized, "_".repeat(collision_count));
        }
    }

    normalized
}

/// Reject `:ml` / `:blk` combined with numeric-only format specifiers (GitHub issues #8, #69, #70).
///
/// Width, precision, alignment, and fill are supported for multiline and indent-block fields;
/// ``sign``, ``zero_pad``, and ``=`` alignment remain unsupported.
pub fn validate_multiline_mvp(spec: &FieldSpec) -> Result<(), FormatParseError> {
    if !matches!(
        spec.field_type,
        FieldType::Multiline | FieldType::IndentBlock
    ) {
        return Ok(());
    }
    if spec.sign.is_some() || spec.zero_pad {
        return Err(FormatParseError::PatternError(
            "Multiline types :ml and :blk do not support sign or zero-padding".to_string(),
        ));
    }
    if spec.alignment == Some('=') {
        return Err(FormatParseError::PatternError(
            "Multiline types :ml and :blk do not support '=' alignment".to_string(),
        ));
    }
    Ok(())
}

/// Check if two field types match (for repeated name validation)
pub fn field_types_match(t1: &FieldType, t2: &FieldType) -> bool {
    match (t1, t2) {
        (FieldType::Custom(a), FieldType::Custom(b)) => a == b,
        (a, b) => std::mem::discriminant(a) == std::mem::discriminant(b),
    }
}

/// Whether two field specs are compatible when the same name appears twice.
pub fn field_specs_match_for_repeat(a: &FieldSpec, b: &FieldSpec) -> bool {
    if !field_types_match(&a.field_type, &b.field_type) {
        return false;
    }
    match (&a.field_type, &b.field_type) {
        (FieldType::DateTimeStrftime, FieldType::DateTimeStrftime) => {
            // Same name may repeat with different strftime fragments (merged at match time).
            true
        }
        (FieldType::Integer, FieldType::Integer) | (FieldType::Float, FieldType::Float) => {
            a.original_type_char == b.original_type_char
        }
        (FieldType::Nested, FieldType::Nested) => a.nested_subpattern == b.nested_subpattern,
        _ => true,
    }
}

/// Parse a field name into a path (for dict-style names like "hello[world]" -> ["hello", "world"])
pub fn parse_field_path(field_name: &str) -> Vec<String> {
    let mut path = Vec::new();
    let mut current = String::new();
    let mut in_brackets = false;

    for ch in field_name.chars() {
        match ch {
            '[' => {
                if !current.is_empty() {
                    path.push(current.clone());
                    current.clear();
                }
                in_brackets = true;
            }
            ']' if in_brackets => {
                if !current.is_empty() {
                    path.push(current.clone());
                    current.clear();
                }
                in_brackets = false;
            }
            _ => {
                current.push(ch);
            }
        }
    }

    if !current.is_empty() {
        path.push(current);
    }

    path
}

/// Recover the original top-level specifications on demand. The compiled
/// FieldSpec loses spelling (e.g. leading zeroes), and retaining all source
/// strings in each compiled layout would penalize parsers that never inspect it.
pub fn field_format_specs(pattern: &str) -> Result<Vec<String>, FormatParseError> {
    let mut chars = pattern.chars().peekable();
    let mut specs = Vec::new();
    while let Some(ch) = chars.next() {
        if ch != '{' {
            continue;
        }
        if chars.peek() == Some(&'{') {
            chars.next();
            continue;
        }
        let (_, _, raw) = parse_field_with_spec(&mut chars, 0)?;
        if chars.next() != Some('}') {
            return Err(FormatParseError::PatternError(
                "Expected '}' after field specification".to_string(),
            ));
        }
        specs.push(raw);
    }
    Ok(specs)
}

/// Parse a single field specification from the pattern
pub fn parse_field(
    chars: &mut std::iter::Peekable<std::str::Chars>,
    nesting_depth: usize,
) -> Result<(FieldSpec, Option<String>), FormatParseError> {
    let (spec, name, _) = parse_field_with_spec(chars, nesting_depth)?;
    Ok((spec, name))
}

fn parse_field_with_spec(
    chars: &mut std::iter::Peekable<std::str::Chars>,
    nesting_depth: usize,
) -> Result<(FieldSpec, Option<String>, String), FormatParseError> {
    let mut spec = FieldSpec::new();
    let mut field_name = String::new();
    let mut in_name = true;

    // Parse field name (before colon or conversion)
    let mut bracket_depth = 0;
    let invalid_key = || {
        FormatParseError::PatternError(
            "Expected non-empty bracketed keys such as [key][subkey]".to_string(),
        )
    };
    while let Some(&ch) = chars.peek() {
        match ch {
            '!' if bracket_depth > 0 => return Err(invalid_key()),
            '[' | ']' if field_name.ends_with('[') => return Err(invalid_key()),
            ']' if bracket_depth == 0 => return Err(invalid_key()),
            ':' => {
                chars.next();
                in_name = false;
                break;
            }
            '!' => {
                chars.next();
                // Skip the conversion character, but never resume the field name.
                chars.next();
                if !matches!(chars.peek(), Some(':' | '}')) {
                    return Err(FormatParseError::PatternError(
                        "Expected ':' or '}' after field conversion".to_string(),
                    ));
                }
                in_name = false;
            }
            '}' => {
                break;
            }
            '[' => {
                bracket_depth += 1;
                field_name.push(ch);
                chars.next();
            }
            ']' => {
                bracket_depth -= 1;
                field_name.push(ch);
                chars.next();
                // A path can start with [a] or a, but every subsequent key
                // needs its own brackets. Reject a[b]c before splitting the path.
                if !matches!(chars.peek(), None | Some('[' | ']' | ':' | '!' | '}')) {
                    return Err(invalid_key());
                }
            }
            '\'' | '"' => {
                // Quote characters in field names indicate quoted keys (not supported)
                if bracket_depth > 0 {
                    return Err(FormatParseError::NotImplementedError(
                        "Quoted keys in field names".to_string(),
                    ));
                }
                // Not in brackets, not a valid name character
                in_name = false;
                break;
            }
            _ => {
                // Allow alphanumeric, underscore, hyphen, dot for field names
                if ch.is_alphanumeric() || ch == '_' || ch == '-' || ch == '.' {
                    field_name.push(ch);
                    chars.next();
                } else {
                    // Not a valid name character, might be format spec
                    in_name = false;
                    break;
                }
            }
        }
    }

    if bracket_depth > 0 {
        return Err(invalid_key());
    }

    // Parse format spec (after colon until closing `}` that ends this field)
    let mut format_spec = String::new();
    if !in_name {
        format_spec = collect_balanced_format_spec(chars)?;
        let trimmed = format_spec.trim();
        if is_nested_format_spec_candidate(trimmed) {
            if nesting_depth >= MAX_NESTED_FORMAT_DEPTH {
                return Err(FormatParseError::PatternError(
                    "Nested format patterns exceed max depth (10)".to_string(),
                ));
            }
            spec.field_type = FieldType::Nested;
            spec.nested_subpattern = Some(trimmed.to_string());
        } else {
            parse_format_spec(&format_spec, &mut spec)?;
        }
        validate_multiline_mvp(&spec)?;
    }

    let name = if field_name.is_empty() {
        None
    } else {
        crate::parser::validate_field_name(&field_name).map_err(FormatParseError::PatternError)?;
        Some(field_name)
    };

    Ok((spec, name, format_spec))
}

/// Parse format specifier string into FieldSpec
pub fn parse_format_spec(format_spec: &str, spec: &mut FieldSpec) -> Result<(), FormatParseError> {
    // Format spec: [[fill]align][sign][#][0][width][,][.precision][type]
    // Examples: "<10", ">", "^5.2f", "+d", "03d", ".2f"

    let mut chars = format_spec.chars().peekable();

    // Parse fill and align (optional)
    // align can be: '<', '>', '^', '='
    if let Some(&ch) = chars.peek() {
        if ch == '<' || ch == '>' || ch == '^' || ch == '=' {
            spec.alignment = Some(ch);
            chars.next();
        } else {
            // Check if we have fill + align (e.g., "x<")
            let mut peek_iter = chars.clone();
            peek_iter.next(); // skip first char
            if let Some(next_ch) = peek_iter.next() {
                if next_ch == '<' || next_ch == '>' || next_ch == '^' || next_ch == '=' {
                    spec.fill = Some(ch);
                    chars.next(); // consume fill
                    spec.alignment = Some(next_ch);
                    chars.next(); // consume align
                }
            }
        }
    }

    // Parse sign (optional): '+', '-', ' '
    if let Some(&ch) = chars.peek() {
        if ch == '+' || ch == '-' || ch == ' ' {
            spec.sign = Some(ch);
            chars.next();
        }
    }

    // Parse # (alternate form) - skip for now
    if chars.peek() == Some(&'#') {
        chars.next();
    }

    // Parse 0 (zero padding)
    if chars.peek() == Some(&'0') {
        spec.zero_pad = true;
        chars.next();
    }

    // Parse width (digits)
    let mut width_str = String::new();
    while let Some(&ch) = chars.peek() {
        if ch.is_ascii_digit() {
            width_str.push(ch);
            chars.next();
        } else {
            break;
        }
    }
    if !width_str.is_empty() {
        if let Ok(w) = width_str.parse::<usize>() {
            if w > crate::parser::MAX_WIDTH_PRECISION {
                return Err(FormatParseError::PatternError(format!(
                    "Width {} exceeds maximum allowed {}",
                    w,
                    crate::parser::MAX_WIDTH_PRECISION
                )));
            }
            spec.width = Some(w);
        }
    }

    // Parse comma (thousands separator)
    if chars.peek() == Some(&',') {
        spec.grouping = true;
        chars.next();
    }

    // Parse precision (.digits)
    if chars.peek() == Some(&'.') {
        chars.next();
        let mut precision_str = String::new();
        while let Some(&ch) = chars.peek() {
            if ch.is_ascii_digit() {
                precision_str.push(ch);
                chars.next();
            } else {
                break;
            }
        }
        if !precision_str.is_empty() {
            if let Ok(p) = precision_str.parse::<usize>() {
                if p > crate::parser::MAX_WIDTH_PRECISION {
                    return Err(FormatParseError::PatternError(format!(
                        "Precision {} exceeds maximum allowed {}",
                        p,
                        crate::parser::MAX_WIDTH_PRECISION
                    )));
                }
                spec.precision = Some(p);
            }
        }
    }

    // Remaining characters: type token(s), optional trailing lookarounds (issue #9)
    let mut type_str = String::new();
    for ch in chars {
        type_str.push(ch);
    }

    if type_str == "%" {
        spec.field_type = FieldType::Percentage;
        return Ok(());
    }
    if type_str.starts_with('%') {
        crate::reject_lookaround_in_strftime(&type_str).map_err(FormatParseError::PatternError)?;
        spec.field_type = FieldType::DateTimeStrftime;
        spec.strftime_format = Some(type_str.clone());
        return Ok(());
    }

    let (type_base, lookaround_tail) = crate::split_type_base_and_lookaround_tail(&type_str);
    if type_base.is_empty() && !lookaround_tail.is_empty() {
        return Err(FormatParseError::PatternError(
            "Type specification must precede lookaround assertions".to_string(),
        ));
    }

    // Extract type name (alphanumeric + underscore) from the type base (not from lookarounds)
    let type_name: String = type_base
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == '_')
        .collect();

    spec.field_type = if type_name.is_empty() {
        FieldType::String
    } else if type_name == "ti" {
        FieldType::DateTimeISO
    } else if type_name == "te" {
        FieldType::DateTimeRFC2822
    } else if type_name == "tg" {
        FieldType::DateTimeGlobal
    } else if type_name == "ta" {
        FieldType::DateTimeUS
    } else if type_name == "tc" {
        FieldType::DateTimeCtime
    } else if type_name == "th" {
        FieldType::DateTimeHTTP
    } else if type_name == "tt" {
        FieldType::DateTimeTime
    } else if type_name == "ts" {
        FieldType::DateTimeSystem
    } else if type_name == "brace" {
        FieldType::BracedContent
    } else if type_name == "ml" {
        FieldType::Multiline
    } else if type_name == "blk" {
        FieldType::IndentBlock
    } else if type_name.len() > 1 {
        FieldType::Custom(type_name)
    } else {
        let type_char = type_name.chars().next().unwrap();
        spec.original_type_char = Some(type_char);
        match type_char {
            's' => FieldType::String,
            'd' | 'i' => FieldType::Integer,
            'b' | 'o' | 'x' | 'X' => FieldType::Integer,
            'n' => FieldType::NumberWithThousands,
            'f' | 'F' => FieldType::Float,
            'e' | 'E' => FieldType::Scientific,
            'g' | 'G' => FieldType::GeneralNumber,
            'l' => FieldType::Letters,
            'w' => FieldType::Word,
            'W' => FieldType::NonLetters,
            'S' => FieldType::NonWhitespace,
            'D' => FieldType::NonDigits,
            c => FieldType::Custom(c.to_string()),
        }
    };

    if !lookaround_tail.is_empty() {
        let (lb, la) = crate::parse_lookaround_tail(lookaround_tail)
            .map_err(FormatParseError::PatternError)?;
        match &spec.field_type {
            FieldType::Integer | FieldType::Float => {
                spec.regex_lookbehind = if lb.is_empty() { None } else { Some(lb) };
                spec.regex_lookahead = if la.is_empty() { None } else { Some(la) };
            }
            _ => {
                return Err(FormatParseError::PatternError("Lookaround assertions are only supported for integer and float format types (d, i, b, o, x, X, f, F)".to_string()));
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod field_format_specs_tests {
    use super::field_format_specs;

    #[test]
    fn preserve_nested_and_padded_specs_without_counting_escaped_braces() {
        let fields = field_format_specs("{{id}} {a!r:03d} {} {v:{x:d}|{y:>5.2f}}").unwrap();
        assert_eq!(fields, ["03d", "", "{x:d}|{y:>5.2f}"]);
        assert!(field_format_specs("{unfinished").is_err());
    }
}

#[cfg(test)]
mod normalize_field_name_tests {
    use super::normalize_field_name;
    use std::collections::HashMap;

    #[test]
    fn dict_style_brackets_map_to_underscores() {
        let mut m = HashMap::new();
        let existing: Vec<Option<String>> = vec![];
        assert_eq!(
            normalize_field_name("hello[world]", &mut m, &existing),
            "hello_world"
        );
        assert_eq!(
            normalize_field_name("hello[foo][baz]", &mut m, &existing),
            "hello_foo_baz"
        );
    }

    #[test]
    fn deep_nested_brackets_normalize() {
        let mut m = HashMap::new();
        assert_eq!(normalize_field_name("a[b[c[d]]]", &mut m, &[]), "a_b_c_d");
    }
}

#[cfg(test)]
mod width_float_boundary_tests {
    use super::parse_pattern;
    use std::collections::HashMap;

    fn capture_groups(pattern: &str, text: &str) -> Vec<String> {
        let (anchored, ..) = parse_pattern(pattern, &HashMap::new(), true, 0).unwrap();
        let re = regex::Regex::new(&anchored).unwrap();
        let caps = re
            .captures(text)
            .unwrap_or_else(|| panic!("pattern {pattern:?} ({anchored}) did not match {text:?}"));
        (1..caps.len())
            .map(|i| caps.get(i).unwrap().as_str().to_string())
            .collect()
    }

    #[test]
    fn string_does_not_consume_padded_float_whitespace() {
        assert_eq!(capture_groups("{:1} {:5.1f}", "A   1.2"), ["A", "  1.2"]);
        assert_eq!(
            capture_groups("{:3} {:6.1f}", "A      1.2"),
            ["A  ", "   1.2"]
        );
        assert_eq!(
            capture_groups("{key:1} {value:5.1F}", "A   1.2"),
            ["A", "  1.2"]
        );
    }

    #[test]
    fn multi_column_record_preserves_field_boundaries() {
        assert_eq!(
            capture_groups(
                " {:4} {:2} {:4} {:1} {:12.3f}",
                " URUM  A    1 P   193030.186"
            ),
            ["URUM", " A", "   1", "P", "  193030.186"]
        );
    }

    #[test]
    fn width_filling_signed_and_longer_strings_still_parse() {
        assert_eq!(capture_groups("{:1} {:5.1f}", "A 123.4"), ["A", "123.4"]);
        assert_eq!(capture_groups("{:1} {:+6.1f}", "A   +1.2"), ["A", "  +1.2"]);
        assert_eq!(
            capture_groups("{:1} {:5.1f}", "ABC   1.2"),
            ["ABC", "  1.2"]
        );
        assert_eq!(
            capture_groups("{:1} {:5.1f}", "A B   1.2"),
            ["A B", "  1.2"]
        );
    }

    #[test]
    fn width_only_strings_without_a_padded_float_are_unchanged() {
        assert_eq!(capture_groups("v: {:3}", "v:     hello"), ["hello"]);
        assert_eq!(
            capture_groups("name: {:5} {:d}", "name:    Bob   5"),
            ["Bob  ", "5"]
        );
        assert_eq!(capture_groups("id {:5}", "id\t\tabcde"), ["abcde"]);
    }

    #[test]
    fn unconstrained_string_separator_stays_greedy() {
        assert_eq!(capture_groups("{} {}", "a   b"), ["a", "b"]);
    }
}
