//! Structural matching. Only inspect captures that can rule out a regex hit.

use super::format_parser::{CompiledFields, Converters, FieldCheck, FieldKey};
use super::matching::LayoutMatch;
use super::optional::OptionalFields;
use super::scan::ScanCursor;
use super::FormatParser;
use crate::error::fancy_regex_match_error;
use crate::types::builtin_convert::{convert_builtin_scalar, ConvertOutcome, ConvertedScalar};
use crate::types::conversion::{converter_key, validate_alignment_precision_for_capture};
use fancy_regex::Captures;
use formatparse_core::parser::pattern::field_specs_match_for_repeat;
use formatparse_core::{FieldSpec, FieldType};
use pyo3::PyResult;
use std::collections::BTreeMap;
use std::sync::Arc;

impl FormatParser {
    fn needs_field_checks(&self) -> bool {
        !self.fields.checks.is_empty()
    }

    pub(super) fn needs_capture_checks(&self) -> bool {
        self.needs_field_checks()
            || self
                .optional
                .as_ref()
                .is_some_and(|o| o.has_dictionary_roots())
    }

    pub(super) fn matches_full(
        &self,
        string: &str,
        case_sensitive: bool,
        converters: Option<&Converters>,
    ) -> PyResult<bool> {
        if !self.needs_capture_checks() && self.optional.is_none() {
            return Ok(self.matches_empty_defaults(string)
                || self
                    .full_regex(case_sensitive)
                    .is_match(string)
                    .map_err(fancy_regex_match_error)?);
        }
        Ok(self
            .select_layout(string, case_sensitive, converters, |_, _| ())?
            .is_some())
    }

    // Equality needs the winning layout, not the parent regex's provisional
    // groups. Ordinary full matches discard it without building a result.
    fn select_layout<'t, T>(
        &self,
        string: &'t str,
        case_sensitive: bool,
        converters: Option<&Converters>,
        selected: impl Fn(&FormatParser, LayoutMatch<'t>) -> T,
    ) -> PyResult<Option<T>> {
        let optional = self.optional.as_deref();
        let evaluate =
            |candidate: &FormatParser, matched: LayoutMatch<'t>| -> PyResult<Option<T>> {
                let valid = match &matched {
                    LayoutMatch::EmptyDefaultStrings => candidate.fields.paths_compatible(optional),
                    LayoutMatch::Regex(caps) => candidate.accepts_structure(
                        caps,
                        string,
                        candidate.capture_remainder,
                        optional,
                        case_sensitive,
                        converters,
                    )?,
                };
                Ok(valid.then(|| selected(candidate, matched)))
            };
        if let Some(matched) = self.capture_layout(string, case_sensitive)? {
            if let Some(result) = evaluate(self, matched)? {
                return Ok(Some(result));
            }
        }
        match optional {
            Some(layouts) => layouts.try_shorter(self, string, case_sensitive, evaluate),
            None => Ok(None),
        }
    }

    pub(super) fn count_structural(
        &self,
        string: &str,
        case_sensitive: bool,
        converters: Option<&Converters>,
    ) -> PyResult<usize> {
        let regex = self.get_search_regex(case_sensitive);
        // Search uses the original layout, even for optional fields.
        if !self.needs_field_checks() {
            return ScanCursor::count_without_captures(regex, string);
        }
        let mut cursor = ScanCursor::new(&self.fields, converters);
        let mut count = 0;
        while let Some(captures) = cursor.next(regex, string)? {
            if self.accepts_structure(&captures, string, false, None, case_sensitive, converters)? {
                cursor.accept();
                count += 1;
            }
        }
        Ok(count)
    }

    fn accepts_structure(
        &self,
        captures: &Captures<'_, str>,
        string: &str,
        capture_remainder: bool,
        optional: Option<&OptionalFields>,
        case_sensitive: bool,
        converters: Option<&Converters>,
    ) -> PyResult<bool> {
        let fields = &self.fields;
        let capture = |i| fields.capture_text(captures, i, string, capture_remainder);
        if let Some(layouts) = optional {
            if let Err(conflict) = layouts.check_dictionary_roots(fields, capture) {
                if fields.rejects_optional_layout(capture, converters) {
                    return Ok(false);
                }
                return Err(conflict);
            }
        }
        for &check in &fields.checks {
            let (first, next) = match check {
                FieldCheck::Validate(i) => {
                    let Some(text) = capture(i) else { continue };
                    if !validate_alignment_precision_for_capture(&fields.field_specs[i], text) {
                        return Ok(false);
                    }
                    if let Some(child) = &fields.nested_parsers[i] {
                        if !child.matches_full(text, case_sensitive, converters)? {
                            return Ok(false);
                        }
                    }
                    continue;
                }
                FieldCheck::Conflict(i) => {
                    if !optional.is_some_and(|o| o.contains(&fields.field_names[i])) {
                        return Ok(false);
                    }
                    continue;
                }
                FieldCheck::Equal(first, next) => (first, next),
            };
            // Optional roots are either omitted or reported as conflicts by
            // check_dictionary_roots. They never supply a value for equality.
            if optional.is_some_and(|o| {
                o.contains(&fields.field_names[first]) || o.contains(&fields.field_names[next])
            }) {
                continue;
            }
            // Skip only fragments of the same date. An independent alias
            // still has to agree with the complete group in either order.
            if fields.strftime_leader[first].is_some() || fields.strftime_leader[next].is_some() {
                if fields.strftime_leader[first] != fields.strftime_leader[next]
                    && !dates_equal((fields, first, capture), (fields, next, capture))
                {
                    return Ok(false);
                }
                continue;
            }
            let (Some(a), Some(b)) = (capture(first), capture(next)) else {
                continue;
            };
            let equal = match (&fields.nested_parsers[first], &fields.nested_parsers[next]) {
                // Only bracket insertion compares child results by their
                // contents. Flat insertion compares distinct result objects.
                (Some(_), Some(_)) if !fields.has_nested_dict_fields[next] => false,
                (Some(left), Some(right)) => {
                    nested_equal((left, a), (right, b), case_sensitive, converters)?
                }
                (None, None) => scalar_equal(
                    &fields.field_specs[first],
                    a,
                    &fields.field_specs[next],
                    b,
                    converters,
                    true,
                ),
                _ => false,
            };
            if !equal {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

impl CompiledFields {
    // Only needed on a conflicting layout. Mirror OptionalFields::accepts:
    // alignment and repeated built-in scalar checks precede root errors,
    // whereas aliases, nested results and custom values are checked later.
    fn rejects_optional_layout<'a>(
        &self,
        capture: impl Fn(usize) -> Option<&'a str>,
        converters: Option<&Converters>,
    ) -> bool {
        let builtin = |i: usize| {
            let spec = &self.field_specs[i];
            if converters.is_some_and(|m| m.contains_key(converter_key(spec))) {
                return None;
            }
            match convert_builtin_scalar(spec, capture(i)?) {
                ConvertOutcome::Ok(value) => Some(value),
                _ => None,
            }
        };
        self.checks.iter().any(|&check| {
            let FieldCheck::Validate(i) = check else { return false };
            capture(i).is_some_and(|text| {
                !validate_alignment_precision_for_capture(&self.field_specs[i], text)
            })
        }) || self.repeated_fields.iter().any(|&(i, j)| {
            matches!((builtin(i), builtin(j)), (Some(a), Some(b)) if !builtin_equal(&a, &b, true))
        })
    }

    // Empty default layouts have no regex captures, but required paths
    // still create dictionaries. Empty optional roots are omitted.
    fn paths_compatible(&self, optional: Option<&OptionalFields>) -> bool {
        self.checks.iter().all(|&check| match check {
            FieldCheck::Conflict(i) => optional.is_some_and(|o| o.contains(&self.field_names[i])),
            _ => true,
        })
    }
}

struct SelectedChild<'t> {
    fields: Arc<CompiledFields>,
    optional: Option<Arc<OptionalFields>>,
    matched: LayoutMatch<'t>,
    text: &'t str,
    remainder: bool,
}

impl SelectedChild<'_> {
    fn capture(&self, i: usize) -> Option<&str> {
        match &self.matched {
            LayoutMatch::EmptyDefaultStrings => Some(""),
            LayoutMatch::Regex(caps) => {
                self.fields.capture_text(caps, i, self.text, self.remainder)
            }
        }
    }

    fn present(&self, i: usize) -> bool {
        !self
            .optional
            .as_ref()
            .is_some_and(|o| o.contains(&self.fields.field_names[i]) && self.capture(i) == Some(""))
    }

    fn value_indices(&self) -> &[(FieldKey, usize)] {
        self.fields.value_indices.get_or_init(|| {
            let mut position = 0;
            let mut indices = BTreeMap::new();
            for (i, name) in self.fields.field_names.iter().enumerate() {
                let key = match name {
                    Some(name) => FieldKey::Named(super::parse_field_path(name)),
                    None => {
                        let key = FieldKey::Positional(position);
                        position += 1;
                        key
                    }
                };
                // A valid optional root cannot replace a required alias:
                // it must be empty when both names refer to the same key.
                if self.optional.as_ref().is_some_and(|o| o.contains(name)) {
                    indices.entry(key).or_insert(i);
                } else {
                    indices.insert(key, i);
                }
            }
            // Sorted paths put a parent immediately before its descendants.
            // A later bracket insertion replaces the parent scalar with a
            // dictionary, so only its leaves belong to the resulting value.
            let mut leaves = Vec::with_capacity(indices.len());
            for (key, i) in indices {
                if let (Some((FieldKey::Named(parent), _)), FieldKey::Named(path)) =
                    (leaves.last(), &key)
                {
                    if path.starts_with(parent) {
                        leaves.pop();
                    }
                }
                leaves.push((key, i));
            }
            leaves
        })
    }
}

// Child evaluation uses a full match even during a search. Its optional
// layout, delimiter boundaries and assertions can all differ from the parent.
fn nested_equal(
    (left, a): (&FormatParser, &str),
    (right, b): (&FormatParser, &str),
    case_sensitive: bool,
    converters: Option<&Converters>,
) -> PyResult<bool> {
    fn select<'t>(
        parser: &FormatParser,
        text: &'t str,
        case_sensitive: bool,
        converters: Option<&Converters>,
    ) -> PyResult<Option<SelectedChild<'t>>> {
        let selected = |p: &FormatParser, matched| SelectedChild {
            fields: p.fields.clone(),
            optional: parser.optional.clone(),
            matched,
            text,
            remainder: p.capture_remainder,
        };
        // Non-optional children have already passed their structural checks.
        if parser.optional.is_none() {
            return Ok(parser
                .capture_layout(text, case_sensitive)?
                .map(|m| selected(parser, m)));
        }
        parser.select_layout(text, case_sensitive, converters, selected)
    }
    let Some(l) = select(left, a, case_sensitive, converters)? else {
        return Ok(false);
    };
    let Some(r) = select(right, b, case_sensitive, converters)? else {
        return Ok(false);
    };
    let mut right_values = r.value_indices().iter().filter(|(_, j)| r.present(*j));
    for (key, i) in l.value_indices().iter().filter(|(_, i)| l.present(*i)) {
        let Some((other, j)) = right_values.next() else {
            return Ok(false);
        };
        if key != other {
            return Ok(false);
        }
        let (i, j) = (*i, *j);
        let (Some(a), Some(b)) = (l.capture(i), r.capture(j)) else {
            return Ok(false);
        };
        let equal =
            if l.fields.strftime_leader[i].is_some() || r.fields.strftime_leader[j].is_some() {
                dates_equal(
                    (&l.fields, i, |k| l.capture(k)),
                    (&r.fields, j, |k| r.capture(k)),
                )
            } else {
                match (&l.fields.nested_parsers[i], &r.fields.nested_parsers[j]) {
                    (Some(x), Some(y)) => nested_equal((x, a), (y, b), case_sensitive, converters)?,
                    (None, None) => scalar_equal(
                        &l.fields.field_specs[i],
                        a,
                        &r.fields.field_specs[j],
                        b,
                        converters,
                        false,
                    ),
                    _ => false,
                }
            };
        if !equal {
            return Ok(false);
        }
    }
    Ok(right_values.next().is_none())
}

// Compare directive text without constructing or validating calendar values.
// Separators can differ between a single field and its split counterpart.
pub(super) struct DateParts {
    regex: regex::Regex,
    compact: Option<regex::Regex>,
    codes: Vec<char>,
}

impl DateParts {
    fn new(format: &str) -> Option<Self> {
        let mut pattern = String::from(r"(?is)\A");
        let mut preferred = pattern.clone();
        let mut codes = Vec::new();
        let mut chars = format.chars();
        while let Some(c) = chars.next() {
            if c != '%' {
                let literal = regex::escape(&c.to_string());
                pattern.push_str(&literal);
                preferred.push_str(&literal);
                continue;
            }
            let code = chars.next()?;
            if code == '%' {
                pattern.push('%');
                preferred.push('%');
                continue;
            }
            codes.push(code);
            let fragment = formatparse_core::strftime_to_regex(&format!("%{code}"));
            // Prefer strptime's component boundaries for adjacent digits
            // (229 = February 29). Fall back to the structural regex when
            // the input is out of range: matching never validates a date.
            let bounded = match code {
                'm' => r"1[0-2]|0?[1-9]",
                'd' => r"3[01]|[12][0-9]|0?[1-9]",
                'H' => r"2[0-3]|[01]?[0-9]",
                'I' => r"1[0-2]|0?[1-9]",
                'M' => r"[0-5]?[0-9]",
                'S' => r"6[01]|[0-5]?[0-9]",
                _ => &fragment,
            };
            pattern.push_str(&format!("({fragment})"));
            preferred.push_str(&format!("({bounded})"));
        }
        pattern.push_str(r"\z");
        preferred.push_str(r"\z");
        let compact = if preferred != pattern {
            regex::Regex::new(&preferred).ok()
        } else {
            None
        };
        Some(Self {
            regex: regex::Regex::new(&pattern).ok()?,
            compact,
            codes,
        })
    }
}

fn dates_equal<'a, 'b>(
    left: (&CompiledFields, usize, impl Fn(usize) -> Option<&'a str>),
    right: (&CompiledFields, usize, impl Fn(usize) -> Option<&'b str>),
) -> bool {
    fn components<'t>(
        (fields, index, capture): (&CompiledFields, usize, impl Fn(usize) -> Option<&'t str>),
    ) -> Option<BTreeMap<char, &'t str>> {
        let parts = fields.date_parts.get_or_init(|| {
            fields
                .field_specs
                .iter()
                .map(|spec| spec.strftime_format.as_deref().and_then(DateParts::new))
                .collect()
        });
        let leader = fields.strftime_leader[index];
        let mut result = BTreeMap::new();
        for (i, part) in parts.iter().enumerate() {
            if i != index && (leader.is_none() || fields.strftime_leader[i] != leader) {
                continue;
            }
            let part = part.as_ref()?;
            let text = capture(i)?;
            let groups = part
                .compact
                .as_ref()
                .and_then(|re| re.captures(text))
                .or_else(|| part.regex.captures(text))?;
            for (n, &code) in part.codes.iter().enumerate() {
                let text = groups.get(n + 1)?.as_str();
                let value = match code {
                    'm' | 'd' | 'H' | 'I' | 'M' | 'S' | 'j' | 'V' => text.trim_start_matches('0'),
                    'f' => text.trim_end_matches('0'),
                    _ => text,
                };
                result.insert(code, value);
            }
        }
        Some(result)
    }
    matches!((components(left), components(right)), (Some(a), Some(b)) if a == b)
}

// Only repeated names need scalar normalization (e.g. 01 and 1). Types
// requiring Python, including dates and custom fields, compare as text.
fn scalar_equal(
    left: &FieldSpec,
    a: &str,
    right: &FieldSpec,
    b: &str,
    converters: Option<&Converters>,
    allow_nan: bool,
) -> bool {
    if converters.is_some_and(|m| {
        m.contains_key(converter_key(left)) || m.contains_key(converter_key(right))
    }) {
        return a == b;
    }
    // Unaligned identical tokens need no normalization. Avoid allocating
    // owned copies of ordinary text even when the two captures differ.
    if left.alignment.is_none()
        && right.alignment.is_none()
        && field_specs_match_for_repeat(left, right)
        && ((allow_nan && a == b)
            || matches!(
                left.field_type,
                FieldType::String
                    | FieldType::Letters
                    | FieldType::Word
                    | FieldType::NonLetters
                    | FieldType::NonWhitespace
                    | FieldType::NonDigits
                    | FieldType::BracedContent
            ))
    {
        return a == b;
    }
    match (
        convert_builtin_scalar(left, a),
        convert_builtin_scalar(right, b),
    ) {
        (ConvertOutcome::Ok(x), ConvertOutcome::Ok(y)) => builtin_equal(&x, &y, allow_nan),
        _ => a == b,
    }
}

fn builtin_equal(x: &ConvertedScalar, y: &ConvertedScalar, allow_nan: bool) -> bool {
    use ConvertedScalar::{Decimal, Float, Integer};
    match (x, y) {
        // Nested result equality uses ordinary Python numeric equality,
        // without the signed NaN exception for direct repetitions.
        (Decimal(x), Decimal(y)) => {
            (allow_nan
                || !x
                    .trim()
                    .trim_start_matches(['+', '-'])
                    .eq_ignore_ascii_case("nan"))
                && super::scan::decimal_equal(x, y)
        }
        (Decimal(d), Integer(i)) | (Integer(i), Decimal(d)) => {
            super::scan::decimal_equal(d, &i.to_string())
        }
        (Decimal(d), Float(f)) | (Float(f), Decimal(d)) => {
            // The smallest binary64 quantum is 2^-1074. Fixed-point
            // formatting at that precision preserves every binary digit.
            !f.is_nan() && super::scan::decimal_equal(d, &format!("{f:.1074}"))
        }
        (Float(x), Float(y)) => x == y || (allow_nan && super::matching::same_nan(*x, *y)),
        (Integer(i), Float(f)) | (Float(f), Integer(i)) => {
            f.fract() == 0.0 && *f as i128 == i128::from(*i)
        }
        _ => x == y,
    }
}
