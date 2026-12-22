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

/// Constraints that a positive lookahead places on a run of decimal digits.
/// Track mandatory positions so that [0-9][78] restricts the second digit,
/// while [0-9][0-6]|[0-9][7-9] still permits every digit at both positions.
enum DelimiterDigits {
    NonNumeric,
    Positions(HashMap<usize, ClassUnicode>),
}

impl DelimiterDigits {
    fn unrestricted() -> Self {
        Self::Positions(HashMap::new())
    }

    fn is_explicit(&self) -> bool {
        match self {
            Self::NonNumeric => true,
            Self::Positions(positions) => positions
                .values()
                .any(|digits| !contains_decimal_set(digits)),
        }
    }

    fn alternatives(choices: impl Iterator<Item = Self>) -> Self {
        choices
            .reduce(|left, right| match (left, right) {
                (Self::NonNumeric, other) | (other, Self::NonNumeric) => other,
                (Self::Positions(mut left), Self::Positions(right)) => {
                    // Only positions constrained on every numeric branch survive.
                    left.retain(|position, digits| {
                        if let Some(other) = right.get(position) {
                            digits.union(other);
                            true
                        } else {
                            false
                        }
                    });
                    Self::Positions(left)
                }
            })
            .unwrap_or_else(Self::unrestricted)
    }
}

fn trailing_delimiter_digits(info: &Info<'_>) -> DelimiterDigits {
    match info.expr {
        Expr::LookAround(_, LookAround::LookAhead) => delimiter_digits(&info.children[0]),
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

fn delimiter_digits(info: &Info<'_>) -> DelimiterDigits {
    use DelimiterDigits::{NonNumeric, Positions};
    match info.expr {
        Expr::Literal { val, .. } => {
            let mut positions = HashMap::new();
            for (index, ch) in val.chars().enumerate() {
                let digits = literal_digits(ch);
                if digits.ranges().is_empty() {
                    return NonNumeric;
                }
                positions.insert(index, digits);
            }
            Positions(positions)
        }
        Expr::GeneralNewline { .. } => NonNumeric,
        Expr::Delegate { inner, .. } => match delimiter_atom_digits(inner) {
            Some(digits) if digits.ranges().is_empty() => NonNumeric,
            Some(digits) => Positions(HashMap::from([(0, digits)])),
            None => DelimiterDigits::unrestricted(),
        },
        Expr::Group(_)
        | Expr::AtomicGroup(_)
        | Expr::Repeat { lo: 1.., .. }
        | Expr::LookAround(_, LookAround::LookAhead) => delimiter_digits(&info.children[0]),
        Expr::Concat(_) => {
            let mut positions = HashMap::new();
            let mut offset = 0usize;
            for child in &info.children {
                let Positions(required) = delimiter_digits(child) else {
                    return NonNumeric;
                };
                for (index, digits) in required {
                    positions
                        .entry(offset.saturating_add(index))
                        .and_modify(|current: &mut ClassUnicode| current.intersect(&digits))
                        .or_insert(digits);
                }
                // Count mandatory repetitions without expanding a large quantifier.
                offset = offset.saturating_add(child.min_size);
            }
            Positions(positions)
        }
        Expr::Alt(_) => DelimiterDigits::alternatives(info.children.iter().map(delimiter_digits)),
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
