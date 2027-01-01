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
use std::borrow::Cow;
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
                    LayoutMatch::Direct(_) => candidate.fields.paths_compatible(optional),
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
            // Reject the entire candidate before descending into any child.
            if fields.rejects_optional_layout(capture, case_sensitive, converters) {
                return Ok(false);
            }
            layouts.check_dictionary_roots(fields, capture)?;
        }
        for &check in &fields.checks {
            let (first, next) = match check {
                FieldCheck::Validate(i) => {
                    let Some(text) = capture(i) else { continue };
                    if !validate_alignment_precision_for_capture(
                        &fields.field_specs[i],
                        text,
                        case_sensitive,
                    ) {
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
                (Some(left), Some(right)) => {
                    nested_equal((left, a), (right, b), case_sensitive, converters)?
                }
                (None, None) => scalar_equal(
                    &fields.field_specs[first],
                    a,
                    &fields.field_specs[next],
                    b,
                    case_sensitive,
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
    // Mirror OptionalFields::accepts for both full and shortened layouts:
    // alignment and repeated built-in scalar checks precede root errors,
    // whereas aliases, nested results and custom values are checked later.
    fn rejects_optional_layout<'a>(
        &self,
        capture: impl Fn(usize) -> Option<&'a str>,
        case_sensitive: bool,
        converters: Option<&Converters>,
    ) -> bool {
        let builtin = |i: usize| {
            let spec = &self.field_specs[i];
            if converters.is_some_and(|m| m.contains_key(converter_key(spec))) {
                return None;
            }
            match convert_builtin_scalar(spec, capture(i)?, case_sensitive) {
                ConvertOutcome::Ok(value) => Some(value),
                _ => None,
            }
        };
        self.checks.iter().any(|&check| {
            let FieldCheck::Validate(i) = check else { return false };
            capture(i).is_some_and(|text| {
                !validate_alignment_precision_for_capture(
                    &self.field_specs[i],
                    text,
                    case_sensitive,
                )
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
            LayoutMatch::Direct(range) => Some(&self.text[range.clone()]),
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
                        case_sensitive,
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
    names: std::collections::HashMap<(char, String), usize>,
}

impl DateParts {
    fn new(format: &str) -> Option<Self> {
        use crate::datetime::strftime::{directive_regex, DirectiveMode};
        let (regex, codes) = directive_regex(format, DirectiveMode::Structural).ok()?;
        // A single directive has no ambiguous boundaries. For compact
        // dates prefer the same split as parsing (e.g. 9912 = 99 + 12).
        let compact = if codes.len() > 1 {
            directive_regex(format, DirectiveMode::Compact)
                .ok()
                .map(|(re, _)| re)
        } else {
            None
        };
        let names = if codes.iter().any(|&code| "aAbB".contains(code)) {
            crate::datetime::strftime::calendar_names().unwrap_or_default()
        } else {
            Default::default()
        };
        Some(Self {
            regex,
            compact,
            codes,
            names,
        })
    }
}

// Canonicalize only the offset spelling, without validating calendar values
// or converting a local time to another time zone.
fn offset_key(text: &str) -> String {
    if text.eq_ignore_ascii_case("Z") {
        return "+000000".to_owned();
    }
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    let mut offset = whole.replace(':', "");
    if offset.len() == 5 {
        offset.push_str("00");
    }
    let fraction = fraction.trim_end_matches('0');
    if !fraction.is_empty() {
        offset.push('.');
        offset.push_str(fraction);
    }
    if offset == "-000000" {
        offset.replace_range(..1, "+");
    }
    offset
}

// Keep ASCII captures borrowed. Strip padding after converting Unicode
// digits so e.g. a non-ASCII zero behaves like an ASCII zero.
fn numeric_component(code: char, text: &str) -> Option<Cow<'_, str>> {
    fn trim(code: char, text: &str) -> &str {
        match code {
            'm' | 'd' | 'M' | 'S' | 'j' | 'V' => text.trim_start().trim_start_matches('0'),
            'f' => text.trim_end_matches('0'),
            _ => text,
        }
    }
    if text.is_ascii() {
        return Some(Cow::Borrowed(trim(code, text)));
    }
    let [digits] = super::scan::normalize_decimal_digits([text])?;
    Some(Cow::Owned(trim(code, &digits).to_owned()))
}

fn dates_equal<'a, 'b>(
    left: (&CompiledFields, usize, impl Fn(usize) -> Option<&'a str>),
    right: (&CompiledFields, usize, impl Fn(usize) -> Option<&'b str>),
) -> bool {
    fn components<'t>(
        (fields, index, capture): (&CompiledFields, usize, impl Fn(usize) -> Option<&'t str>),
    ) -> Option<BTreeMap<char, Cow<'t, str>>> {
        let parts = pyo3::Python::attach(|py| {
            fields.date_parts.get_or_init(py, || {
                fields
                    .field_specs
                    .iter()
                    .map(|spec| spec.strftime_format.as_deref().and_then(DateParts::new))
                    .collect()
            })
        });
        let leader = fields.strftime_leader[index];
        let mut hour = None;
        let mut pm = false;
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
                // Apply directives in input order. Alternative spellings
                // of the same component overwrite one another, as in strptime.
                match code {
                    'y' | 'Y' => {
                        let mut year = numeric_component(code, text)?;
                        if code == 'y' {
                            let short = year.parse::<u16>().ok()?;
                            let century = if short <= 68 { 2000 } else { 1900 };
                            year = Cow::Owned((century + short).to_string());
                        }
                        result.insert('Y', year);
                    }
                    'H' | 'I' => hour = Some((code, numeric_component(code, text)?)),
                    'p' => pm = text.eq_ignore_ascii_case("pm"),
                    'z' => {
                        result.insert(
                            code,
                            Cow::Owned(offset_key(&numeric_component(code, text)?)),
                        );
                    }
                    'a' | 'A' | 'b' | 'B' => {
                        let key = (code, text.to_lowercase());
                        let value = part.names.get(&key).map(usize::to_string).unwrap_or(key.1);
                        let component = if matches!(code, 'a' | 'A') { 'u' } else { 'm' };
                        result.insert(component, Cow::Owned(value));
                    }
                    'w' | 'u' => {
                        let day = numeric_component(code, text)?;
                        // Sunday is 0 in %w and 7 in %u.
                        result.insert(
                            'u',
                            if code == 'w' && day == "0" {
                                Cow::Borrowed("7")
                            } else {
                                day
                            },
                        );
                    }
                    'W' | 'U' => {
                        // The last week directive chooses both the week
                        // number and whether weeks start on Monday or Sunday.
                        result.remove(&if code == 'W' { 'U' } else { 'W' });
                        result.insert(code, numeric_component(code, text)?);
                    }
                    'm' | 'd' | 'M' | 'S' | 'j' | 'V' | 'G' | 'f' => {
                        result.insert(code, numeric_component(code, text)?);
                    }
                    _ => {
                        result.insert(code, Cow::Borrowed(text));
                    }
                }
            }
        }
        // %p can precede or follow %I. It has no effect if %H wins.
        if let Some((code, text)) = hour {
            let value = match (code, text.trim_start().parse::<u8>()) {
                ('I', Ok(h @ 1..=12)) => Cow::Owned((h % 12 + if pm { 12 } else { 0 }).to_string()),
                ('I', _) => {
                    // Out-of-range hours still match structurally. Keep the
                    // meridiem because the hour cannot be converted to %H.
                    result.insert('p', Cow::Borrowed(if pm { "pm" } else { "am" }));
                    text
                }
                ('H', Ok(h)) => Cow::Owned(h.to_string()),
                _ => text,
            };
            result.insert('H', value);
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
    case_sensitive: bool,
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
        convert_builtin_scalar(left, a, case_sensitive),
        convert_builtin_scalar(right, b, case_sensitive),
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
