use super::field_filter::FieldFilter;
use super::unencoded::Unencoded;
use crate::match_rs::Evaluation;
use crate::parser::matching::{
    capture::strftime_merge_leader_per_field, field_capture_count, match_layout,
    CapturedMatchContext, GroupCount, LayoutMatch, RegexMatchContext,
};
use crate::pattern_cache::{ConverterSnapshot, FunctionPattern};
use crate::result::ParseResult;
use fancy_regex::Regex;
use formatparse_core::parser::pattern::ComposedPattern;
use formatparse_core::parser::MAX_FIELDS;
use formatparse_core::{FieldSpec, FieldType};
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, OnceLock};

pub(crate) type Converters = HashMap<String, Py<PyAny>>;

#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum FieldKey {
    Positional(usize),
    Named(Vec<String>),
}

#[derive(Clone, Copy)]
pub(super) enum FieldCheck {
    Validate(usize),
    Equal(usize, usize),
}

/// Field layout produced at pattern-compile time (narrow interface for matchers).
#[derive(Default)]
pub(crate) struct CompiledFields {
    /// First fragment of each merged datetime, indexed by field.
    pub strftime_leader: Vec<Option<usize>>,
    /// Only split dates into directives when comparing merged fields to aliases.
    pub(super) date_parts: pyo3::sync::PyOnceLock<Vec<Option<super::match_only::DateParts>>>,
    pub repeated_fields: Vec<(usize, usize)>,
    /// Checks in capture order, so rejected candidates stop before later errors.
    pub(super) checks: Vec<FieldCheck>,
    /// Final output keys for comparing nested results by value.
    pub(super) value_indices: OnceLock<Vec<(FieldKey, usize)>>,
    pub field_specs: Vec<FieldSpec>,
    pub field_names: Vec<Option<String>>,
    pub normalized_names: Vec<Option<String>>,
    /// Outer regex capture for each field, including unnamed fields.
    pub capture_indices: Vec<usize>,
    pub has_nested_dict_fields: Vec<bool>,
    /// Scans use the complete layout, so they cannot omit an optional parent.
    pub(super) has_optional_parent: bool,
    pub nested_parsers: Vec<Option<Arc<FormatParser>>>,
    pub field_count: usize,
    whole_input: bool,
    prefix_len: usize,
    suffix_len: usize,
    field_filter: Option<Box<FieldFilter>>,
    direct_string: bool,
    leading_text: Option<LeadingText>,
    literal_field: Option<Box<LiteralField>>,
}

enum LeadingText {
    Literal(usize),
    Integer,
}

// Find a short terminal decimal and its full whitespace separator. Other
// integer spellings, non-ASCII boundaries and ambiguous signs use the regex.
fn leading_integer_ranges(input: &str) -> Option<[std::ops::Range<usize>; 2]> {
    const MAX_TAIL: usize = 128;
    let bytes = input.as_bytes();
    let limit = bytes.len().saturating_sub(MAX_TAIL);
    let mut start = bytes.len();
    while start > limit && bytes[start - 1].is_ascii_digit() {
        start -= 1;
    }
    if start == bytes.len() || start == limit {
        return None;
    }
    if matches!(bytes[start - 1], b'+' | b'-') {
        start -= 1;
    }
    let mut separator = start;
    while separator > limit && matches!(bytes[separator - 1], b' ' | b'\t'..=b'\r') {
        separator -= 1;
    }
    if separator == start || separator == limit {
        return None;
    }
    let preceding = bytes[separator - 1];
    if !preceding.is_ascii() || matches!(preceding, b'+' | b'-') {
        return None;
    }
    Some([0..separator, start..bytes.len()])
}

const MAX_LITERAL_CHECK: usize = 32;

/// A single self-contained capture between fixed ASCII literals.
struct LiteralField {
    prefix: usize,
    suffix: usize,
    anchored: String,
    sensitive: OnceLock<Option<Regex>>,
    insensitive: OnceLock<Option<Regex>>,
}

impl LiteralField {
    fn compile(format: &str, regex: &str, prefix: usize, suffix: usize) -> Option<Self> {
        // Verify that removing the exact escaped literals leaves just the
        // field wrapper. Escaped braces and flexible whitespace can add terms.
        let group = regex
            .strip_prefix(&regex::escape(&format[..prefix]))?
            .strip_suffix(&regex::escape(&format[format.len() - suffix..]))?;
        if !matches!(
            fancy_regex::Expr::parse_tree(group).ok()?.expr,
            fancy_regex::Expr::Group(_)
        ) {
            return None;
        }
        Some(Self {
            prefix,
            suffix,
            anchored: format!("^{group}$"),
            sensitive: OnceLock::new(),
            insensitive: OnceLock::new(),
        })
    }

    fn rejects_field_start(&self, format: &[u8], string: &str, fields: &CompiledFields) -> bool {
        let filter = fields.field_filter.as_deref();
        // For a short suffix the ordinary class filter and literal checks
        // suffice. Avoid walking a folded prefix just to skip the sample.
        if filter.is_some() && self.suffix <= MAX_LITERAL_CHECK {
            return false;
        }
        let Some((prefix, mut rest)) = string.as_bytes().split_at_checked(self.prefix) else {
            return true;
        };
        // An ASCII literal consumes one character per byte even when a
        // case fold such as K uses more bytes in the input. The full regex
        // still decides whether those characters actually match.
        if !prefix.is_ascii() {
            let mut chars = string.chars();
            if chars.nth(self.prefix - 1).is_none() {
                return true;
            }
            rest = chars.as_str().as_bytes();
        }
        let Some(width) = rest.len().checked_sub(self.suffix) else {
            return true;
        };
        if let Some(filter) = filter {
            if filter.rejects_start(&rest[..width]) {
                return true;
            }
        } else {
            // Only integers use this layout without a character class.
            // Custom fills and zero-length precision bounds need the regex.
            let spec = &fields.field_specs[0];
            if spec.fill.is_some() || spec.precision.is_some() {
                return false;
            }
            let valid_start = match rest.first() {
                Some(b'0'..=b'9' | b'+' | b'-' | b' ' | b'\t') => true,
                Some(b'a'..=b'f' | b'A'..=b'F') => {
                    matches!(spec.original_type_char, Some('x' | 'X'))
                }
                _ => false,
            };
            if !valid_start {
                return true;
            }
        }

        // Sample the field before scanning a long suffix. Stop at its
        // first possible start since a fold can move that boundary left.
        if width <= 1 || self.suffix <= MAX_LITERAL_CHECK {
            return false;
        }
        let suffix_start = format[format.len() - self.suffix];
        let mut sample = rest[..width.min(MAX_LITERAL_CHECK)]
            .iter()
            .copied()
            .take_while(|b| b.is_ascii() && !b.eq_ignore_ascii_case(&suffix_start));
        if let Some(filter) = filter {
            sample.any(|b| !filter.allows_byte(b))
        } else {
            // Allow all integer radices, signs and whitespace in any order.
            sample.any(|b| {
                !b.is_ascii_hexdigit()
                    && !matches!(b, b'x' | b'X' | b'o' | b'O' | b'+' | b'-' | b' ' | b'\t')
            })
        }
    }

    // Only build the requested mode after both literals match. Remember a
    // failed build so later rows use the full regex without retrying.
    fn regex(&self, sensitive: bool) -> Option<&Regex> {
        if sensitive {
            self.sensitive
                .get_or_init(|| formatparse_core::build_regex(&self.anchored).ok())
        } else {
            self.insensitive
                .get_or_init(|| formatparse_core::build_case_insensitive_regex(&self.anchored))
        }
        .as_ref()
    }
}

enum LiteralMatch {
    Field(std::ops::Range<usize>),
    Mismatch,
    Unicode,
}

const LITERAL_BLOCK: usize = 64;

// A fold consumes one character, so the next ASCII run can be compared in
// blocks again. Leave dense Unicode and the folds themselves to the regex.
fn folded_prefix_mismatch(mut input: &str, mut expected: &[u8]) -> bool {
    let mut folds = 0;
    while !expected.is_empty() {
        let n = expected.len().min(LITERAL_BLOCK);
        let Some(actual) = input.as_bytes().get(..n) else {
            return true;
        };
        let block = &expected[..n];
        if actual == block || actual.eq_ignore_ascii_case(block) {
            input = &input[n..];
            expected = &expected[n..];
            continue;
        }
        if actual.is_ascii() {
            return true;
        }
        let i = actual
            .iter()
            .zip(block)
            .position(|(a, b)| !a.eq_ignore_ascii_case(b))
            .expect("block differs ignoring ASCII case");
        if actual[i].is_ascii() {
            return true;
        }
        folds += 1;
        if folds == MAX_LITERAL_CHECK {
            return false;
        }
        // The preceding bytes matched ASCII, so i is a character boundary
        // even when the block ends partway through this character.
        let mut rest = input[i..].chars();
        rest.next();
        input = rest.as_str();
        expected = &expected[i + 1..];
    }
    false
}

// A suffix typo is conclusive only on the outside of the first fold.
fn folded_suffix_mismatch(actual: &[u8], expected: &[u8]) -> bool {
    let mut blocks = actual
        .rchunks(LITERAL_BLOCK)
        .zip(expected.rchunks(LITERAL_BLOCK));
    let Some((a, b)) = blocks.find(|(a, b)| a != b && !a.eq_ignore_ascii_case(b)) else {
        return false;
    };
    a.iter()
        .zip(b)
        .rfind(|(a, b)| !a.eq_ignore_ascii_case(b))
        .is_some_and(|(byte, _)| byte.is_ascii())
}

/// Compare each end independently. Only a multibyte character in a literal
/// can shift its boundary through case folding (e.g. K matching K).
#[inline]
fn check_literals(
    format: &[u8],
    string: &str,
    prefix: usize,
    suffix: usize,
    sensitive: bool,
) -> LiteralMatch {
    let input = string.as_bytes();
    if input.len() < prefix + suffix {
        return LiteralMatch::Mismatch;
    }
    let end = input.len() - suffix;
    let mut unicode = false;
    for (actual, expected, from_end) in [
        (&input[..prefix], &format[..prefix], false),
        (&input[end..], &format[format.len() - suffix..], true),
    ] {
        if actual == expected || (!sensitive && actual.eq_ignore_ascii_case(expected)) {
            continue;
        }
        if sensitive || actual.is_ascii() {
            return LiteralMatch::Mismatch;
        }
        let mismatch = if from_end {
            folded_suffix_mismatch(actual, expected)
        } else {
            folded_prefix_mismatch(string, expected)
        };
        if mismatch {
            return LiteralMatch::Mismatch;
        }
        unicode = true;
    }
    if unicode {
        LiteralMatch::Unicode
    } else {
        LiteralMatch::Field(prefix..end)
    }
}

#[pyclass(module = "_formatparse", from_py_object)]
/// Compiled format pattern for parsing strings.
///
/// Construct with :func:`formatparse.compile` (or ``FormatParser(pattern, extra_types=...)`` in Python).
///
/// **Custom types:** converters passed as ``extra_types`` at compile time are stored
/// and merged with any ``extra_types`` passed per call to ``parse`` or ``search``
/// (per-call keys override stored keys).
///
/// **Pickling:** Only the pattern string is serialized. If the parser was built
/// with ``extra_types``, those converters are **not** restored after unpickling;
/// call ``compile(pattern, extra_types=...)`` again with the same mapping.
pub struct FormatParser {
    #[pyo3(get)]
    // Note: This field is actually used in __getstate__, format getter, and accessed from Python.
    // The dead_code warning is a false positive - the compiler doesn't recognize PyO3 getter usage.
    pub pattern: String,
    pub(crate) optional: Option<Arc<super::optional::OptionalFields>>,
    pub(crate) source: Arc<ComposedPattern>,
    pub(crate) group_counts: Arc<BTreeMap<String, GroupCount>>,
    // Cloning a Regex creates a fresh search cache. Share the warmed engines
    // across parsers returned by repeated compile() calls.
    pub(crate) regex: Arc<Regex>,
    pub(crate) capture_remainder: bool,
    pub(crate) regex_str: String, // Store the regex string for _expression property
    pub(crate) regex_case_insensitive: Option<Arc<Regex>>,
    pub(crate) search_regex: Arc<Regex>,
    pub(crate) search_regex_case_insensitive: Option<Arc<Regex>>,
    pub(crate) fields: Arc<CompiledFields>,
    #[allow(dead_code)]
    pub(crate) name_mapping: std::collections::HashMap<String, String>, // Map normalized -> original
    pub(super) function_pattern: Option<Arc<FunctionPattern>>,
    pub(super) input_validation: super::input::InputValidation,
    pub(crate) stored_extra_types: Option<HashMap<String, Py<PyAny>>>, // Store extra_types for use during conversion
    pub(crate) allows_empty_default_string_match: bool, // True iff parse("") can use empty-field fast path (issue #16)
}

impl FormatParser {
    pub fn new(pattern: &str) -> PyResult<Self> {
        Self::new_with_extra_types(pattern, None)
    }

    pub fn new_with_extra_types(
        pattern: &str,
        extra_types: Option<HashMap<String, Py<PyAny>>>,
    ) -> PyResult<Self> {
        let pattern_owned = crate::pattern_normalize::prepare_compiled_pattern(pattern)?;
        let mut snapshot = Python::attach(|py| ConverterSnapshot::read(py, extra_types.as_ref()));
        snapshot.source.format = pattern_owned;
        let parser = Self::from_source(Arc::new(snapshot.source), Arc::new(snapshot.group_counts))?;
        Ok(parser.bind_converters(extra_types))
    }

    /// Only the caller's parser owns Python objects. The shared cache keeps
    /// the compiled fragments and group counts independently of the bindings.
    pub(crate) fn bind_converters(mut self, extra_types: Option<Converters>) -> Self {
        self.function_pattern = extra_types
            .as_ref()
            .and_then(|types| FunctionPattern::new(&self, types))
            .map(Arc::new);
        self.stored_extra_types = extra_types;
        self
    }

    /// Derive layouts from the already validated regex fragments. Evaluation
    /// overrides supply values only, even when a layout is first tried later.
    pub(super) fn shorter_layout(&self, pattern: String) -> PyResult<Self> {
        Self::from_source(
            Self::source_for_pattern(&self.source, pattern),
            Default::default(),
        )
    }

    fn source_for_pattern(source: &ComposedPattern, format: String) -> Arc<ComposedPattern> {
        Arc::new(ComposedPattern {
            format,
            custom_patterns: source.custom_patterns.clone(),
            composed_types: source.composed_types.clone(),
        })
    }

    pub(crate) fn from_source(
        source: Arc<ComposedPattern>,
        group_counts: Arc<BTreeMap<String, GroupCount>>,
    ) -> PyResult<Self> {
        let locale = crate::datetime::strftime::locale_patterns(&source.format)?;
        let (
            mut regex_str_with_anchors,
            regex_str,
            field_specs,
            field_names,
            normalized_names,
            name_mapping,
            allows_empty_default_string_match,
        ) = source
            .compile_with_locale(true, &locale)
            .map_err(crate::parser::pattern::pattern_compile_error_to_py)?;

        // Search/findall use a separate compile path without "empty delimited" `.*?` groups so
        // unanchored matching does not stop early (e.g. `{}, {}` on "Hello, World").
        let (regex_str_search_anchored, ..) = source
            .compile_with_locale(false, &locale)
            .map_err(crate::parser::pattern::pattern_compile_error_to_py)?;

        // Validate field count
        if field_specs.len() > MAX_FIELDS {
            return Err(PyValueError::new_err(format!(
                "Pattern contains {} fields, which exceeds the maximum allowed count of {}",
                field_specs.len(),
                MAX_FIELDS
            )));
        }

        let nested_parsers = {
            let mut out = Vec::with_capacity(field_specs.len());
            for spec in &field_specs {
                if matches!(spec.field_type, FieldType::Nested) {
                    let sub = spec.nested_subpattern.as_ref().ok_or_else(|| {
                        PyValueError::new_err("internal error: nested field missing subpattern")
                    })?;
                    // Nested fields receive the parent's converters at evaluation
                    // time. A second copy here would outlive the root's snapshot.
                    out.push(Some(Arc::new(Self::from_source(
                        Self::source_for_pattern(&source, sub.clone()),
                        Arc::clone(&group_counts),
                    )?)));
                } else {
                    out.push(None);
                }
            }
            out
        };
        // A nested or composed pattern can reuse a name from its parent.
        // Regex name lookup would then select the last group of that name.
        // Count each field wrapper and its inner groups once, at compile time.
        let mut capture_indices = Vec::with_capacity(field_specs.len());
        let mut next = 1usize;
        for spec in &field_specs {
            let groups = field_capture_count(spec, &source.custom_patterns, &group_counts)?;
            capture_indices.push(next);
            next = next
                .checked_add(groups)
                .and_then(|n| n.checked_add(1 + usize::from(spec.has_alignment_capture())))
                .ok_or_else(|| PyValueError::new_err("Invalid regex capture count"))?;
        }

        // Pre-compute which fields have nested dict names (contain '[')
        // This avoids checking original_name.contains('[') in the hot path
        let has_nested_dict_fields: Vec<bool> = field_names
            .iter()
            .map(|name_opt| name_opt.as_ref().map(|n| n.contains('[')).unwrap_or(false))
            .collect();

        // A final DOTALL .*? followed by $ always takes the entire remainder.
        // Keep its empty group as a start marker so the prefix still determines
        // delimiter choice, whitespace consumption and capture numbering. Leave
        // regex_str intact for composition and use the original search pattern.
        let capture_remainder = field_specs.last().is_some_and(|spec| {
            if !spec.is_default_unconstrained_string() || spec.regex_lookahead.is_some() {
                return false;
            }
            match normalized_names.last().and_then(Option::as_deref) {
                Some(name) => regex_str_with_anchors.ends_with(&format!("(?P<{name}>.*?)$")),
                None => regex_str_with_anchors.ends_with("(.*?)$"),
            }
        });
        if capture_remainder {
            regex_str_with_anchors.truncate(regex_str_with_anchors.len() - ".*?)$".len());
            regex_str_with_anchors.push(')');
        }

        // Build regex with DOTALL flag
        let regex = formatparse_core::build_regex(&regex_str_with_anchors)
            .map_err(crate::error::core_error_to_py_err)?;

        let regex_search_anchored = formatparse_core::build_regex(&regex_str_search_anchored)
            .map_err(crate::error::core_error_to_py_err)?;

        // Build case-insensitive regex
        let regex_case_insensitive =
            formatparse_core::build_case_insensitive_regex(&regex_str_with_anchors);

        // Pre-compile search regex variants (without anchors)
        let search_regex =
            formatparse_core::build_search_regex(regex_search_anchored.as_str(), true)
                .map_err(crate::error::core_error_to_py_err)?;
        let search_regex_case_insensitive =
            formatparse_core::build_search_regex(regex_search_anchored.as_str(), false).ok();

        let optional = super::optional::OptionalFields::compile(&source.format)?.map(Arc::new);
        let is_optional = |i: usize| {
            optional
                .as_ref()
                .is_some_and(|o| o.contains(&field_names[i]))
        };
        let mut first_by_name = HashMap::new();
        let mut repeated_fields = Vec::new();
        let mut checks = Vec::new();
        let strftime_leader = strftime_merge_leader_per_field(&field_specs, &field_names);
        let mut first_by_path = BTreeMap::<Vec<String>, usize>::new();

        let has_brackets = has_nested_dict_fields.iter().any(|&v| v);
        for (i, name) in field_names.iter().enumerate() {
            let spec = &field_specs[i];
            let alignment = spec.alignment.is_some()
                && spec.precision.is_some()
                && matches!(
                    spec.field_type,
                    FieldType::String | FieldType::Multiline | FieldType::IndentBlock
                );
            let nested = nested_parsers[i].as_ref().is_some_and(|child| {
                // Assertions in a child must not see the parent's
                // prefix or suffix. Custom regexes may contain either.
                child.needs_capture_checks()
                    || child.fields.field_specs.iter().any(|field| {
                        matches!(field.field_type, FieldType::Custom(_))
                            || field.regex_lookahead.is_some()
                            || field.regex_lookbehind.is_some()
                    })
            });
            if alignment || nested {
                checks.push(FieldCheck::Validate(i));
            }
            if let Some(name) = name {
                let first = *first_by_name.entry(name).or_insert(i);
                if first != i {
                    repeated_fields.push((first, i));
                }
                // Later fragments contribute to the leader, not a new
                // assignment. Retain the pair above for the scan cursor.
                if strftime_leader[i].is_some_and(|leader| leader != i) {
                    continue;
                }
                if first != i {
                    checks.push(FieldCheck::Equal(first, i));
                }
                if has_brackets {
                    let path = super::parse_field_path(name);
                    let original = first_by_path.entry(path).or_insert(i);
                    if first == i && *original != i {
                        checks.push(FieldCheck::Equal(*original, i));
                        // A required alias such as [a] still owns the path
                        // when an earlier optional {a?} is omitted.
                        if is_optional(*original) {
                            *original = i;
                        }
                    }
                }
            }
        }
        // Distinct paths sort immediately before their first descendant.
        // Comparing adjacent entries catches either capture order and skips
        // repeated names and equivalent bracket spellings.
        let mut has_optional_parent = false;
        for ((parent, &i), (child, &j)) in first_by_path.iter().zip(first_by_path.iter().skip(1)) {
            if child.starts_with(parent) {
                if is_optional(i) {
                    has_optional_parent = true;
                    continue;
                }
                return Err(PyValueError::new_err(format!(
                    "Field '{}' conflicts with '{}': a captured value cannot also be a dictionary parent",
                    field_names[i].as_deref().unwrap(),
                    field_names[j].as_deref().unwrap(),
                )));
            }
        }
        let field_count = field_specs.len();
        // A sole custom capture between the anchors already has known bounds.
        // Leave inner groups, padding captures and match-start resets to captures().
        let whole_input = field_count == 1
            && matches!(field_specs[0].field_type, FieldType::Custom(_))
            && !field_specs[0].has_alignment_capture()
            && !regex_str.contains(r"\K")
            && regex_str
                .strip_prefix('(')
                .and_then(|s| s.strip_suffix(')'))
                .is_some_and(|body| !body.contains(['(', ')']));
        // A lone plain DOTALL .+? capture spans every nonempty input. Require
        // the exact full regex so literals, assertions and custom types cannot
        // enter this layout. Empty inputs continue through the usual path.
        let direct_string = optional.is_none()
            && field_count == 1
            && field_specs[0].is_default_unconstrained_string()
            && match normalized_names[0].as_deref() {
                Some(name) => regex_str_with_anchors == format!("^(?P<{name}>.+?)$"),
                None => regex_str_with_anchors == "^(.+?)$",
            };
        // Bound the extra work on hits. Stop at escaped braces and leave
        // flexible whitespace, Unicode literals and optional layouts to the regex.
        let (mut prefix_len, mut suffix_len) = (0, 0);
        if optional.is_none() && field_count != 0 {
            let fmt = &source.format;
            if let Some((prefix, _)) = fmt.split_once(['{', '}']) {
                let prefix = prefix.trim_end();
                if prefix.is_ascii() {
                    prefix_len = prefix.len();
                }
            }
            if let Some((_, suffix)) = fmt.rsplit_once(['{', '}']) {
                if suffix.is_ascii() && suffix.trim_end() == suffix {
                    suffix_len = suffix.len();
                }
            }
        }
        // The exact generated grammar proves that a leading plain string
        // has no context-dependent checks or extra capture groups.
        let leading_text = if optional.is_none()
            && !has_brackets
            && checks.is_empty()
            && field_specs
                .first()
                .is_some_and(FieldSpec::is_default_unconstrained_string)
        {
            let group = |i: usize, body: &str| match normalized_names[i].as_deref() {
                Some(name) => format!("(?P<{name}>{body})"),
                None => format!("({body})"),
            };
            if field_count == 1
                && suffix_len != 0
                && regex_str_with_anchors
                    == format!(
                        "^{}{}$",
                        group(0, ".*?"),
                        regex::escape(&source.format[source.format.len() - suffix_len..])
                    )
            {
                Some(LeadingText::Literal(suffix_len))
            } else if field_count == 2
                && matches!(field_specs[1].field_type, FieldType::Integer)
                && matches!(field_specs[1].original_type_char, Some('d' | 'i'))
                && regex_str_with_anchors
                    == format!(
                        r"^{}\s+{}$",
                        group(0, ".+?"),
                        group(
                            1,
                            r"[+-]?(?:0[xX][0-9a-fA-F]+|0[oO][0-7]+|0[bB][01]+|[ \t]*[0-9]+)"
                        )
                    )
            {
                Some(LeadingText::Integer)
            } else {
                None
            }
        } else {
            None
        };
        let field_filter = if (prefix_len != 0 || suffix_len != 0 || whole_input)
            && optional.is_none()
            && field_count == 1
            && matches!(field_specs[0].field_type, FieldType::Custom(_))
        {
            FieldFilter::compile(&regex_str).map(Box::new)
        } else {
            None
        };
        // Integer grammar and a single repeated class need no surrounding
        // context. In particular, never isolate a custom assertion or backreference.
        let literal_field = if prefix_len + suffix_len > MAX_LITERAL_CHECK
            && field_count == 1
            && (field_filter.is_some() || matches!(field_specs[0].field_type, FieldType::Integer))
            && field_specs[0].regex_lookahead.is_none()
            && field_specs[0].regex_lookbehind.is_none()
        {
            LiteralField::compile(&source.format, &regex_str, prefix_len, suffix_len).map(Box::new)
        } else {
            None
        };
        Ok(Self {
            optional,
            pattern: source.format.clone(),
            source,
            group_counts,
            regex: Arc::new(regex),
            regex_str,
            capture_remainder,
            regex_case_insensitive: regex_case_insensitive.map(Arc::new),
            search_regex: Arc::new(search_regex),
            search_regex_case_insensitive: search_regex_case_insensitive.map(Arc::new),
            fields: Arc::new(CompiledFields {
                repeated_fields,
                checks,
                value_indices: OnceLock::new(),
                date_parts: pyo3::sync::PyOnceLock::new(),
                strftime_leader,
                field_specs,
                field_names,
                normalized_names,
                capture_indices,
                has_nested_dict_fields,
                has_optional_parent,
                nested_parsers,
                field_count,
                whole_input,
                prefix_len: prefix_len.min(MAX_LITERAL_CHECK),
                suffix_len: suffix_len.min(MAX_LITERAL_CHECK),
                field_filter,
                direct_string,
                leading_text,
                literal_field,
            }),
            name_mapping,
            function_pattern: None,
            input_validation: Default::default(),
            stored_extra_types: None,
            allows_empty_default_string_match,
        })
    }

    pub fn search_pattern(
        &self,
        string: &str,
        case_sensitive: bool,
        extra_types: Option<HashMap<String, Py<PyAny>>>,
        evaluate_result: bool,
    ) -> PyResult<Option<Py<PyAny>>> {
        self.search_pattern_at(string, case_sensitive, extra_types, evaluate_result, 0)
    }

    pub(crate) fn search_pattern_at(
        &self,
        string: &str,
        case_sensitive: bool,
        extra_types: Option<HashMap<String, Py<PyAny>>>,
        evaluate_result: bool,
        char_offset: usize,
    ) -> PyResult<Option<Py<PyAny>>> {
        let regex = self.get_search_regex(case_sensitive);
        Python::attach(|py| {
            let evaluation = Evaluation::new(evaluate_result, extra_types.as_ref())?;
            let empty = HashMap::new();
            let ctx = CapturedMatchContext {
                pattern: &self.pattern,
                case_sensitive,
                fields: &self.fields,
                py,
                custom_converters: extra_types.as_ref().unwrap_or(&empty),
                evaluation: &evaluation,
            };
            let mut cursor = super::scan::ScanCursor::new(&self.fields, extra_types.as_ref())?;
            while let Some(captures) = cursor.next(regex, string)? {
                if let Some(result) = cursor
                    .resolve(captures, regex, string, &ctx, None)
                    .map_err(|err| evaluation.annotate(err, string, Some(char_offset)))?
                {
                    return Ok(Some(result));
                }
            }
            Ok(None)
        })
    }

    pub(crate) fn parse_internal(
        &self,
        string: &str,
        case_sensitive: bool,
        extra_types: Option<&HashMap<String, Py<PyAny>>>,
        evaluate_result: bool,
    ) -> PyResult<Option<Py<PyAny>>> {
        let matched = self.capture_layout(string, case_sensitive)?;
        // Defer evaluation state (including the Python converter dictionary)
        // until a layout matches or an optional field can still be omitted.
        if matched.is_none() && self.optional.is_none() {
            return Ok(None);
        }
        let evaluation = Evaluation::new(evaluate_result, extra_types)?;
        self.finish_parse(string, matched, case_sensitive, extra_types, &evaluation)
            .map_err(|err| evaluation.annotate(err, string, Some(0)))
    }

    pub(crate) fn parse_with_evaluation(
        &self,
        string: &str,
        case_sensitive: bool,
        extra_types: Option<&HashMap<String, Py<PyAny>>>,
        evaluation: &Evaluation,
    ) -> PyResult<Option<Py<PyAny>>> {
        let matched = self.capture_layout(string, case_sensitive)?;
        self.finish_parse(string, matched, case_sensitive, extra_types, evaluation)
    }

    /// Finish a full-pattern attempt, including any shorter optional layouts.
    pub(super) fn finish_parse(
        &self,
        string: &str,
        matched: Option<LayoutMatch<'_>>,
        case_sensitive: bool,
        extra_types: Option<&Converters>,
        evaluation: &Evaluation,
    ) -> PyResult<Option<Py<PyAny>>> {
        if let Some(matched) = matched {
            if let Some(result) = self.evaluate_layout(
                self,
                string,
                matched,
                case_sensitive,
                extra_types,
                evaluation,
            )? {
                return Ok(Some(result));
            }
        }
        if let Some(optional) = &self.optional {
            return optional.try_shorter(self, string, case_sensitive, |candidate, matched| {
                candidate.evaluate_layout(
                    self,
                    string,
                    matched,
                    case_sensitive,
                    extra_types,
                    evaluation,
                )
            });
        }
        Ok(None)
    }

    #[inline]
    pub(super) fn literal_mismatch(&self, string: &str, case_sensitive: bool) -> bool {
        let input = string.as_bytes();
        let format = self.pattern.as_bytes();
        if self.fields.prefix_len == 0 && self.fields.suffix_len == 0 {
            return false;
        }
        if self.fields.literal_field.is_some() {
            return matches!(
                check_literals(
                    format,
                    string,
                    self.fields.prefix_len,
                    self.fields.suffix_len,
                    case_sensitive
                ),
                LiteralMatch::Mismatch
            );
        }
        // Scan from each end so a multibyte case fold (e.g. K to k)
        // reaches the regex engine before any misaligned byte comparison.
        let differs = |a: u8, b: u8| a != b && (case_sensitive || !a.eq_ignore_ascii_case(&b));
        let n = self.fields.prefix_len;
        if input.len() < n {
            return true;
        }
        for (&a, &b) in input.iter().zip(format).take(n) {
            if differs(a, b) {
                return case_sensitive || a.is_ascii();
            }
        }
        let n = self.fields.suffix_len;
        if input.len() < n {
            return true;
        }
        for (&a, &b) in input.iter().rev().zip(format.iter().rev()).take(n) {
            if differs(a, b) {
                return case_sensitive || a.is_ascii();
            }
        }
        false
    }

    /// [`Self::literal_mismatch`] for a row that has no UTF-8 yet. It may miss
    /// a mismatch, but never reports one for a row that could match.
    pub(super) fn literal_mismatch_chars(&self, row: &Unencoded<'_>, case_sensitive: bool) -> bool {
        let format = self.pattern.as_bytes();
        let prefix = &format[..self.fields.prefix_len];
        let suffix = &format[format.len() - self.fields.suffix_len..];
        // Stop at the first difference from each end. Ignoring case, a
        // non-ASCII character can still fold to the literal (e.g. K to k).
        let compare = |i: usize, b: &u8| {
            let (a, b) = (row.char_at(i), char::from(*b));
            let same =
                a == Some(b) || (!case_sensitive && a.is_some_and(|a| a.eq_ignore_ascii_case(&b)));
            (!same).then(|| case_sensitive || a.is_some_and(|a| a.is_ascii()))
        };
        let end = row.len() - suffix.len();
        let first = prefix.iter().enumerate().find_map(|(i, b)| compare(i, b));
        let last = || {
            let mut suffix = suffix.iter().enumerate().rev();
            suffix.find_map(|(i, b)| compare(end + i, b))
        };
        first == Some(true) || last() == Some(true)
    }

    /// Whether the first character of a required field already rules out a match.
    pub(super) fn field_start_mismatch(&self, row: &Unencoded<'_>) -> bool {
        self.fields
            .field_filter
            .as_ref()
            .is_some_and(|f| f.rejects_char_at(|i| row.char_at(i)))
    }

    pub(super) fn capture_layout<'t>(
        &self,
        string: &'t str,
        case_sensitive: bool,
    ) -> PyResult<Option<LayoutMatch<'t>>> {
        if self.matches_empty_defaults(string) {
            return Ok(Some(LayoutMatch::Direct(0..0)));
        }
        if self.fields.direct_string && !string.is_empty() {
            return Ok(Some(LayoutMatch::Direct(0..string.len())));
        }
        match &self.fields.leading_text {
            Some(LeadingText::Literal(suffix)) => {
                let sensitive = case_sensitive || self.regex_case_insensitive.is_none();
                if let LiteralMatch::Field(range) =
                    check_literals(self.pattern.as_bytes(), string, 0, *suffix, sensitive)
                {
                    return Ok(Some(LayoutMatch::Direct(range)));
                }
            }
            Some(LeadingText::Integer) => {
                if let Some(ranges) = leading_integer_ranges(string) {
                    return Ok(Some(LayoutMatch::DirectPair(ranges)));
                }
            }
            None => {}
        }
        // This layout already reflects the current pattern and any per-call
        // overrides. The original parser's filter may no longer apply.
        if let Some(field) = &self.fields.literal_field {
            if field.rejects_field_start(self.pattern.as_bytes(), string, &self.fields) {
                return Ok(None);
            }
        }
        if self
            .fields
            .field_filter
            .as_ref()
            .is_some_and(|f| f.rejects(string))
        {
            return Ok(None);
        }
        if let Some(field) = &self.fields.literal_field {
            let sensitive = case_sensitive || self.regex_case_insensitive.is_none();
            match check_literals(
                self.pattern.as_bytes(),
                string,
                field.prefix,
                field.suffix,
                sensitive,
            ) {
                LiteralMatch::Mismatch => return Ok(None),
                LiteralMatch::Unicode => {}
                LiteralMatch::Field(range) => {
                    if let Some(regex) = field.regex(sensitive) {
                        return Ok(regex
                            .is_match(&string[range.clone()])
                            .map_err(crate::error::fancy_regex_match_error)?
                            .then_some(LayoutMatch::Direct(range)));
                    }
                }
            }
        }
        let regex = self.full_regex(case_sensitive);
        if self.fields.whole_input && self.optional.is_none() {
            return Ok(regex
                .is_match(string)
                .map_err(crate::error::fancy_regex_match_error)?
                .then_some(LayoutMatch::Direct(0..string.len())));
        }
        Ok(regex
            .captures(string)
            .map_err(crate::error::fancy_regex_match_error)?
            .map(LayoutMatch::Regex))
    }

    pub(super) fn matches_empty_defaults(&self, string: &str) -> bool {
        string.is_empty() && self.allows_empty_default_string_match && self.fields.field_count > 0
    }

    pub(super) fn full_regex(&self, case_sensitive: bool) -> &Regex {
        if case_sensitive {
            &self.regex
        } else {
            self.regex_case_insensitive.as_ref().unwrap_or(&self.regex)
        }
    }

    pub(super) fn evaluate_layout(
        &self,
        original: &FormatParser,
        string: &str,
        matched: LayoutMatch<'_>,
        case_sensitive: bool,
        extra_types: Option<&HashMap<String, Py<PyAny>>>,
        evaluation: &Evaluation,
    ) -> PyResult<Option<Py<PyAny>>> {
        Python::attach(|py| {
            match_layout(
                matched,
                &RegexMatchContext {
                    string,
                    capture_remainder: self.capture_remainder,
                    case_sensitive,
                    original,
                    optional: original.optional.as_deref(),
                    fields: &self.fields,
                    py,
                    custom_converters: extra_types.unwrap_or(&HashMap::new()),
                    evaluation,
                },
            )
        })
    }

    /// Get the search regex for a given case sensitivity
    pub(crate) fn get_search_regex(&self, case_sensitive: bool) -> &Arc<Regex> {
        if case_sensitive {
            &self.search_regex
        } else {
            self.search_regex_case_insensitive
                .as_ref()
                .unwrap_or(&self.search_regex)
        }
    }

    /// Parse one capture slice with this parser's pattern (nested fields, issue #12).
    pub(crate) fn parse_nested_capture(
        &self,
        slice: &str,
        ctx: &CapturedMatchContext<'_>,
    ) -> PyResult<Option<Py<ParseResult>>> {
        let py = ctx.py;
        let mut merged = HashMap::new();
        if let Some(ref stored) = self.stored_extra_types {
            for (k, v) in stored {
                merged.insert(k.clone(), v.clone_ref(py));
            }
        }
        for (k, v) in ctx.custom_converters {
            merged.insert(k.clone(), v.clone_ref(py));
        }
        let opt =
            self.parse_with_evaluation(slice, ctx.case_sensitive, Some(&merged), ctx.evaluation)?;
        let Some(obj) = opt else {
            return Ok(None);
        };
        let bound = obj.bind(py);
        crate::result::normalize_python_result_spans(bound, slice)?;
        let pr = bound.cast::<ParseResult>().map_err(|_| {
            PyValueError::new_err("internal error: nested parse did not return ParseResult")
        })?;
        Ok(Some(pr.clone().unbind()))
    }
}

impl Clone for FormatParser {
    fn clone(&self) -> Self {
        Python::attach(|py| Self {
            optional: self.optional.clone(),
            pattern: self.pattern.clone(),
            source: Arc::clone(&self.source),
            group_counts: Arc::clone(&self.group_counts),
            regex: Arc::clone(&self.regex),
            capture_remainder: self.capture_remainder,
            regex_str: self.regex_str.clone(),
            regex_case_insensitive: self.regex_case_insensitive.clone(),
            search_regex: Arc::clone(&self.search_regex),
            search_regex_case_insensitive: self.search_regex_case_insensitive.clone(),
            fields: Arc::clone(&self.fields),
            name_mapping: self.name_mapping.clone(),
            function_pattern: self.function_pattern.clone(),
            input_validation: Default::default(),
            stored_extra_types: self.stored_extra_types.as_ref().map(|m| {
                m.iter()
                    .map(|(k, v)| (k.clone(), v.clone_ref(py)))
                    .collect()
            }),
            allows_empty_default_string_match: self.allows_empty_default_string_match,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sole_plain_string_uses_the_entire_input() {
        let compile = |format: &str| {
            let source = ComposedPattern {
                format: format.into(),
                ..Default::default()
            };
            FormatParser::from_source(Arc::new(source), Default::default()).unwrap()
        };
        let row = "雪".repeat(4096);
        for pattern in ["{}", "{message}"] {
            let parser = compile(pattern);
            for sensitive in [false, true] {
                assert!(matches!(
                    parser.capture_layout(&row, sensitive).unwrap(),
                    Some(LayoutMatch::Direct(range)) if range == (0..row.len())
                ));
            }
        }
        for pattern in ["prefix{v}", "{v}suffix", "{v:.2}", "{v:3}", "{v:d}"] {
            let parser = compile(pattern);
            assert!(parser.capture_layout("雪", false).unwrap().is_none());
        }
        assert!(matches!(
            compile("{v?}").capture_layout(&row, false).unwrap(),
            Some(LayoutMatch::Regex(_))
        ));
        let source = ComposedPattern {
            format: "{v:Token}".into(),
            custom_patterns: HashMap::from([("Token".into(), r"\d+".into())]),
            ..Default::default()
        };
        let parser = FormatParser::from_source(Arc::new(source), Default::default()).unwrap();
        assert!(parser.capture_layout("雪", false).unwrap().is_none());
    }

    #[test]
    fn unicode_in_the_field_does_not_hide_literal_misses() {
        let check = |input: &str| check_literals(b"kk{v}ss", input, 2, 2, false);
        assert!(matches!(check("kkα!s"), LiteralMatch::Mismatch));
        assert!(matches!(check("k!αss"), LiteralMatch::Mismatch));
        assert!(matches!(check("Kkα!s"), LiteralMatch::Mismatch));
        assert!(matches!(check("kkαsſ"), LiteralMatch::Unicode));
        assert!(matches!(check("Kkαss"), LiteralMatch::Unicode));
        assert!(matches!(check("KKαss"), LiteralMatch::Field(range) if range == (2..4)));
    }

    #[test]
    fn ascii_typos_outside_a_unicode_fold_still_reject_the_row() {
        let check = |input: &str| check_literals(b"aak{v}sbb", input, 3, 3, false);
        assert!(matches!(check("A!Kxsbb"), LiteralMatch::Mismatch));
        assert!(matches!(check("aakxſ!B"), LiteralMatch::Mismatch));
        assert!(matches!(check("aaKxſ!B"), LiteralMatch::Mismatch));
        assert!(matches!(check("AaKxſbB"), LiteralMatch::Unicode));
    }

    #[test]
    fn folded_literals_check_typos_across_block_boundaries() {
        for distance in [63, 64, 65, 127, 128, 129, 511] {
            let edge = "a".repeat(distance);
            let format = format!("{edge}k{{v}}s{edge}");
            let check = |row: &str| {
                check_literals(format.as_bytes(), row, distance + 1, distance + 1, false)
            };
            let typo = format!("{}!", "A".repeat(distance - 1));
            let reversed = format!("!{}", "A".repeat(distance - 1));
            assert!(matches!(
                check(&format!("{typo}K1ſ{edge}")),
                LiteralMatch::Mismatch
            ));
            assert!(matches!(
                check(&format!("{edge}K1ſ{reversed}")),
                LiteralMatch::Mismatch
            ));
            assert!(matches!(
                check(&format!("{edge}K1ſ{edge}")),
                LiteralMatch::Unicode
            ));
        }
    }

    #[test]
    fn prefix_checks_resume_after_multibyte_folds() {
        for pad in [0, LITERAL_BLOCK - 1, LITERAL_BLOCK, LITERAL_BLOCK + 1] {
            let lead = "a".repeat(pad);
            let tail = "b".repeat(512);
            let prefix = format!("{lead}ks{tail}");
            let format = format!("{prefix}{{v}}!");
            let check = |row: &str| check_literals(format.as_bytes(), row, prefix.len(), 1, false);
            let row = format!("{lead}Kſ{}1!", tail.to_uppercase());
            assert!(matches!(check(&row), LiteralMatch::Unicode));
            for offset in [0, 30, 63, 64, 65, 255, 511] {
                let mut wrong = row.clone();
                let i = pad + "Kſ".len() + offset;
                wrong.replace_range(i..=i, "?");
                assert!(matches!(check(&wrong), LiteralMatch::Mismatch));
            }
        }
    }

    #[test]
    fn early_field_check_stops_at_possible_suffix_starts_and_the_sample_limit() {
        let prefix = "a".repeat(MAX_LITERAL_CHECK + 1);
        let tail = "b".repeat(128);
        for kind in ["d", "Word"] {
            let source = ComposedPattern {
                format: format!("{prefix}{{v:{kind}}}s{tail}"),
                custom_patterns: HashMap::from([("Word".into(), r"\w+".into())]),
                ..Default::default()
            };
            let parser = FormatParser::from_source(Arc::new(source), Default::default()).unwrap();
            let field = parser.fields.literal_field.as_ref().unwrap();
            let rejects = |value: &str| {
                field.rejects_field_start(
                    parser.pattern.as_bytes(),
                    &format!("{prefix}{value}ſ{tail}"),
                    &parser.fields,
                )
            };
            assert!(rejects("1!"));
            assert!(rejects(&format!("{}!", "1".repeat(MAX_LITERAL_CHECK - 1))));
            assert!(!rejects(&format!("{}!", "1".repeat(MAX_LITERAL_CHECK))));
            assert!(!rejects("1S!"));
            assert!(!rejects("1ſ!"));
        }
    }

    #[test]
    fn field_sample_follows_the_actual_end_of_a_folded_prefix() {
        let tail = "b".repeat(128);
        for kind in ["d", "Word"] {
            let source = ComposedPattern {
                format: format!("key=s{{v:{kind}}}s{tail}"),
                custom_patterns: HashMap::from([("Word".into(), r"\w+".into())]),
                ..Default::default()
            };
            let parser = FormatParser::from_source(Arc::new(source), Default::default()).unwrap();
            let field = parser.fields.literal_field.as_ref().unwrap();
            let rejects = |row: &str| {
                field.rejects_field_start(parser.pattern.as_bytes(), row, &parser.fields)
            };
            for prefix in ["Key=s", "key=ſ", "Key=ſ"] {
                assert!(rejects(&format!("{prefix}!S{tail}")));
                assert!(rejects(&format!("{prefix}1!S{tail}")));
                assert!(rejects(&format!("{prefix}1!ſ{tail}")));
                assert!(!rejects(&format!("{prefix}1S{tail}")));
                assert!(!rejects(&format!("{prefix}1ſ{tail}")));
            }
            assert!(rejects("KK"));
            assert!(rejects(&format!("Key=s{tail}")));
        }
    }

    #[test]
    fn early_prefix_fold_still_checks_both_literals() {
        let suffix = "b".repeat(128);
        for len in [4, MAX_LITERAL_CHECK, MAX_LITERAL_CHECK + 1, 512] {
            let pad = "a".repeat(len - 4);
            let format = format!("key={pad}{{v}}{suffix}");
            let check =
                |row: &str| check_literals(format.as_bytes(), row, len, suffix.len(), false);
            let typo = format!("K!y={pad}1{suffix}");
            assert!(matches!(check(&typo), LiteralMatch::Mismatch));
            let valid = format!("Key={pad}1{suffix}");
            assert!(matches!(check(&valid), LiteralMatch::Unicode));
            for distance in [MAX_LITERAL_CHECK, MAX_LITERAL_CHECK + 1, suffix.len()] {
                let mut wrong = valid.clone();
                let index = wrong.len() - distance;
                wrong.replace_range(index..=index, "!");
                assert!(matches!(check(&wrong), LiteralMatch::Mismatch));
            }
        }
    }

    #[test]
    fn field_regexes_are_lazy_per_case_mode() {
        let prefix = "k".repeat(64);
        let source = ComposedPattern {
            format: format!("{prefix}{{v:d}}!"),
            ..Default::default()
        };
        let parser = FormatParser::from_source(Arc::new(source), Default::default()).unwrap();
        let field = parser.fields.literal_field.as_ref().unwrap();
        let row = format!("{prefix}1!");
        assert!(parser
            .capture_layout(&format!("{prefix}1?"), false)
            .unwrap()
            .is_none());
        assert!(field.insensitive.get().is_none());
        assert!(field.sensitive.get().is_none());

        assert!(matches!(
            parser.capture_layout(&row, false).unwrap(),
            Some(LayoutMatch::Direct(_))
        ));
        assert!(matches!(field.insensitive.get(), Some(Some(_))));
        assert!(field.sensitive.get().is_none());
        assert!(matches!(
            parser.capture_layout(&row, true).unwrap(),
            Some(LayoutMatch::Direct(_))
        ));
        assert!(matches!(field.sensitive.get(), Some(Some(_))));
    }
}
