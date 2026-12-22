//! Regex patterns for custom field types.

use super::OffsetSuffixField;
use crate::types::definitions::{FieldSpec, FieldType};
use fancy_regex::internal::{
    analyze, AnalyzeContext, Info, FLAG_IGNORE_NUMBERED_GROUPS_WHEN_NAMED_GROUPS_EXIST,
    FLAG_UNICODE,
};
use fancy_regex::{Expr, LookAround};
use regex_syntax::ast::{Ast, Flags, GroupKind};
use regex_syntax::hir::{Class, ClassUnicode, ClassUnicodeRange, HirKind};
use std::collections::HashMap;
use std::sync::LazyLock;

static DECIMAL_DIGITS: LazyLock<ClassUnicode> = LazyLock::new(|| {
    let hir = regex_syntax::Parser::new()
        .parse(r"\d")
        .expect("the Unicode digit class is a valid regex");
    let HirKind::Class(Class::Unicode(digits)) = hir.into_kind() else {
        unreachable!("the Unicode digit class translates to a Unicode class");
    };
    digits
});

/// A custom suffix can delimit an offset when its regex consumes a bounded,
/// nonempty span. The lookahead must leave capture groups to the actual field.
pub(super) fn bounded_offset_suffix(pattern: &str) -> Option<OffsetSuffixField> {
    let (prefix, body, _) = crate::rewrite_field_fragments_for_engine_anchor(pattern, "");
    match regex_syntax::ast::parse::Parser::new().parse(&body) {
        Ok(ast) => regular_offset_suffix(prefix, &body, ast),
        Err(_) => fancy_offset_suffix(prefix, &body),
    }
}

fn regular_offset_suffix(prefix: String, pattern: &str, mut ast: Ast) -> Option<OffsetSuffixField> {
    let hir = regex_syntax::hir::translate::Translator::new()
        .translate(pattern, &ast)
        .ok()?;
    let minimum = hir.properties().minimum_len()?;
    hir.properties().maximum_len()?;
    if minimum == 0 && !has_consuming_prefix(&prefix) {
        return None;
    }
    let captures = remove_captures(&mut ast);
    Some(OffsetSuffixField {
        bare: Some(format!("{prefix}(?:{ast})")),
        captures,
        ..OffsetSuffixField::default()
    })
}

fn fancy_offset_suffix(prefix: String, pattern: &str) -> Option<OffsetSuffixField> {
    let flags = FLAG_UNICODE | FLAG_IGNORE_NUMBERED_GROUPS_WHEN_NAMED_GROUPS_EXIST;
    let tree = Expr::parse_tree_with_flags(pattern, flags).ok()?;
    // A numbered reference in an embedded regex may refer to a group outside
    // the custom field, so standalone analysis cannot establish its width.
    if (!tree.backrefs.is_empty() && tree.named_groups.is_empty())
        || !has_regular_match_extent(&tree.expr)
    {
        return None;
    }
    let info = analyze(&tree, AnalyzeContext::default()).ok()?;
    if info.max_size == usize::MAX || (info.min_size == 0 && !has_consuming_prefix(&prefix)) {
        return None;
    }
    let captures = info.end_group() - info.start_group();
    let explicit_delimiter = trailing_delimiter_digits(&info).is_explicit();
    if captures == 0 {
        Some(OffsetSuffixField {
            bare: Some(format!("{prefix}(?:{pattern})")),
            explicit_delimiter,
            ..OffsetSuffixField::default()
        })
    } else {
        // Call the actual field to test its captures and backreferences without
        // putting a second copy of its groups in the lookahead.
        Some(OffsetSuffixField {
            captures,
            subroutine_prefix: Some(prefix),
            explicit_delimiter,
            ..OffsetSuffixField::default()
        })
    }
}

/// One way to rule out a numeric continuation. Each position must avoid
/// the listed digits. For example, to rule out [0-9]7|8[0-9], the first
/// digit must differ from 8 and the second must differ from 7.
type Exclusions = HashMap<usize, ClassUnicode>;

/// A sequence fails if any required atom fails. An alternation fails only
/// when the same continuation can fail every branch.
struct DelimiterDigits(Vec<Exclusions>);

impl DelimiterDigits {
    fn unrestricted() -> Self {
        Self(Vec::new())
    }

    fn non_numeric() -> Self {
        // Every digit sequence fails, with no constraints on its digits.
        Self(vec![Exclusions::new()])
    }

    fn is_explicit(&self) -> bool {
        !self.0.is_empty()
    }

    fn atom(position: usize, digits: ClassUnicode) -> Self {
        if digits.ranges().is_empty() {
            Self::non_numeric()
        } else if contains_decimal_set(&digits) {
            Self::unrestricted()
        } else {
            Self(vec![HashMap::from([(position, digits)])])
        }
    }

    fn sequence(parts: impl Iterator<Item = Self>) -> Self {
        let mut ways = Vec::new();
        for part in parts {
            if part.0.iter().any(HashMap::is_empty) {
                return Self::non_numeric();
            }
            ways.extend(part.0);
        }
        Self(ways)
    }

    fn alternatives(choices: impl Iterator<Item = Self>) -> Self {
        // Keep a bounded number of witnesses instead of expanding every
        // combination. Every retained witness must still exclude every branch.
        const MAX_WITNESSES: usize = 64;
        let mut ways = vec![Exclusions::new()];
        for choice in choices {
            if choice.0.iter().any(HashMap::is_empty) {
                continue;
            }
            ways = ways
                .iter()
                .flat_map(|left| {
                    choice
                        .0
                        .iter()
                        .filter_map(move |right| combine_exclusions(left, right))
                })
                .take(MAX_WITNESSES)
                .collect();
            if ways.is_empty() {
                break;
            }
        }
        Self(ways)
    }
}

fn combine_exclusions(left: &Exclusions, right: &Exclusions) -> Option<Exclusions> {
    let mut merged = left.clone();
    for (&position, digits) in right {
        if let Some(existing) = merged.get_mut(&position) {
            existing.union(digits);
            if contains_decimal_set(existing) {
                return None;
            }
        } else {
            merged.insert(position, digits.clone());
        }
    }
    Some(merged)
}

fn trailing_delimiter_digits(info: &Info<'_>) -> DelimiterDigits {
    match info.expr {
        Expr::LookAround(_, LookAround::LookAhead) => delimiter_digits(&info.children[0], 0),
        Expr::Group(_) | Expr::AtomicGroup(_) | Expr::Repeat { lo: 1.., .. } => {
            trailing_delimiter_digits(&info.children[0])
        }
        Expr::Concat(_) => {
            for child in info.children.iter().rev() {
                let digits = trailing_delimiter_digits(child);
                if digits.is_explicit() || child.max_size != 0 {
                    return digits;
                }
            }
            DelimiterDigits::unrestricted()
        }
        Expr::Alt(_) => {
            DelimiterDigits::alternatives(info.children.iter().map(trailing_delimiter_digits))
        }
        _ => DelimiterDigits::unrestricted(),
    }
}

fn contains_decimal_set(digits: &ClassUnicode) -> bool {
    // Unicode decimal digit sets occupy consecutive runs of zero through nine.
    DECIMAL_DIGITS.ranges().iter().any(|range| {
        let start = u32::from(range.start());
        let end = u32::from(range.end());
        (start..=end).step_by(10).any(|zero| {
            digits.ranges().iter().any(|allowed| {
                u32::from(allowed.start()) <= zero && u32::from(allowed.end()) >= zero + 9
            })
        })
    })
}

fn delimiter_digits(info: &Info<'_>, position: usize) -> DelimiterDigits {
    match info.expr {
        Expr::Literal { val, .. } => {
            DelimiterDigits::sequence(val.chars().enumerate().map(|(index, ch)| {
                DelimiterDigits::atom(position.saturating_add(index), literal_digits(ch))
            }))
        }
        Expr::GeneralNewline { .. } => DelimiterDigits::non_numeric(),
        Expr::Delegate { inner, .. } => delimiter_atom_digits(inner)
            .map_or_else(DelimiterDigits::unrestricted, |digits| {
                DelimiterDigits::atom(position, digits)
            }),
        Expr::Group(_)
        | Expr::AtomicGroup(_)
        | Expr::Repeat { lo: 1.., .. }
        | Expr::LookAround(_, LookAround::LookAhead) => {
            delimiter_digits(&info.children[0], position)
        }
        Expr::Concat(_) => {
            let mut offset = position;
            DelimiterDigits::sequence(info.children.iter().map(|child| {
                let digits = delimiter_digits(child, offset);
                // Skip mandatory repetitions without expanding a large quantifier.
                offset = offset.saturating_add(child.min_size);
                digits
            }))
        }
        Expr::Alt(_) => DelimiterDigits::alternatives(
            info.children
                .iter()
                .map(|child| delimiter_digits(child, position)),
        ),
        _ => DelimiterDigits::unrestricted(),
    }
}

fn literal_digits(ch: char) -> ClassUnicode {
    let mut digits = ClassUnicode::new([ClassUnicodeRange::new(ch, ch)]);
    digits.intersect(&DECIMAL_DIGITS);
    digits
}

fn delimiter_atom_digits(pattern: &str) -> Option<ClassUnicode> {
    let hir = regex_syntax::Parser::new().parse(pattern).ok()?;
    let mut class = match hir.into_kind() {
        HirKind::Class(Class::Unicode(class)) => class,
        HirKind::Class(Class::Bytes(class)) => ClassUnicode::new(class.iter().map(|range| {
            ClassUnicodeRange::new(char::from(range.start()), char::from(range.end()))
        })),
        HirKind::Literal(literal) => {
            return std::str::from_utf8(&literal.0)
                .ok()?
                .chars()
                .next()
                .map(literal_digits);
        }
        _ => return None,
    };
    class.intersect(&DECIMAL_DIGITS);
    Some(class)
}

fn has_consuming_prefix(prefix: &str) -> bool {
    Expr::parse_tree(prefix).is_ok_and(|tree| {
        analyze(&tree, AnalyzeContext::default()).is_ok_and(|info| info.min_size > 0)
    })
}

/// Limit width analysis to expressions that preserve the normal match extent.
fn has_regular_match_extent(expr: &Expr) -> bool {
    matches!(
        expr,
        Expr::Empty
            | Expr::Any { .. }
            | Expr::Assertion(_)
            | Expr::Literal { .. }
            | Expr::GeneralNewline { .. }
            | Expr::Concat(_)
            | Expr::Alt(_)
            | Expr::Group(_)
            | Expr::LookAround(_, _)
            | Expr::Repeat { .. }
            | Expr::Delegate { .. }
            | Expr::Backref { .. }
            | Expr::AtomicGroup(_)
    ) && expr.children_iter().all(has_regular_match_extent)
}

fn remove_captures(ast: &mut Ast) -> usize {
    match ast {
        Ast::Group(group) => {
            let capturing = group.is_capturing();
            if capturing {
                group.kind = GroupKind::NonCapturing(Flags {
                    span: group.span,
                    items: Vec::new(),
                });
            }
            usize::from(capturing) + remove_captures(&mut group.ast)
        }
        Ast::Repetition(repetition) => remove_captures(&mut repetition.ast),
        Ast::Alternation(alternation) => alternation.asts.iter_mut().map(remove_captures).sum(),
        Ast::Concat(concat) => concat.asts.iter_mut().map(remove_captures).sum(),
        _ => 0,
    }
}

pub(crate) fn pattern(spec: &FieldSpec, custom_patterns: &HashMap<String, String>) -> String {
    match &spec.field_type {
        FieldType::BracedContent => {
            // Placeholder: named patterns use special regex in the PyO3 pattern compiler.
            r".*?".to_string()
        }
        FieldType::Nested => spec
            .nested_regex_body
            .as_deref()
            .unwrap_or(r"[\s\S]*?")
            .to_string(),
        FieldType::Boolean => {
            "true|false|True|False|TRUE|FALSE|1|0|yes|no|Yes|No|YES|NO|on|off|On|Off|ON|OFF"
                .to_string()
        }
        FieldType::Custom(name) => spec
            .nested_regex_body
            .clone()
            .or_else(|| custom_patterns.get(name).cloned())
            .unwrap_or_else(|| r"\S+".to_string()),
        _ => unreachable!("pattern() called with wrong field type"),
    }
}
