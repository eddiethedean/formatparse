//! Regex patterns for custom field types.

use super::OffsetSuffixField;
use crate::types::definitions::{FieldSpec, FieldType};
use fancy_regex::internal::{
    analyze, AnalyzeContext, Info, FLAG_IGNORE_NUMBERED_GROUPS_WHEN_NAMED_GROUPS_EXIST,
    FLAG_UNICODE,
};
use fancy_regex::{Expr, LookAround};
use regex_syntax::ast::{Ast, Flags, GroupKind};
use regex_syntax::hir::{Class, ClassUnicode, HirKind};
use std::collections::HashMap;
use std::sync::LazyLock;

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
    let maximum = hir.properties().maximum_len()?;
    if minimum == 0 && !has_consuming_prefix(&prefix) {
        return None;
    }
    let captures = remove_captures(&mut ast);
    Some(OffsetSuffixField {
        bare: Some(format!("{prefix}(?:{ast})")),
        captures,
        variable_width: minimum != maximum,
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
    let explicit_delimiter = has_trailing_delimiter(&info);
    if captures == 0 {
        Some(OffsetSuffixField {
            bare: Some(format!("{prefix}(?:{pattern})")),
            variable_width: info.min_size != info.max_size,
            explicit_delimiter,
            ..OffsetSuffixField::default()
        })
    } else {
        // Call the actual field to test its captures and backreferences without
        // putting a second copy of its groups in the lookahead.
        Some(OffsetSuffixField {
            captures,
            subroutine_prefix: Some(prefix),
            variable_width: info.min_size != info.max_size,
            explicit_delimiter,
            ..OffsetSuffixField::default()
        })
    }
}

/// A trailing assertion can establish the field boundary itself if it requires
/// a nondigit at that position on every matching path.
fn has_trailing_delimiter(info: &Info<'_>) -> bool {
    match info.expr {
        Expr::LookAround(_, LookAround::LookAhead) => starts_with_nondigit(&info.children[0]),
        Expr::Group(_) | Expr::AtomicGroup(_) | Expr::Repeat { lo: 1.., .. } => {
            has_trailing_delimiter(&info.children[0])
        }
        Expr::Concat(_) => {
            for child in info.children.iter().rev() {
                if has_trailing_delimiter(child) {
                    return true;
                }
                if child.max_size != 0 {
                    break;
                }
            }
            false
        }
        Expr::Alt(_) => info.children.iter().all(has_trailing_delimiter),
        _ => false,
    }
}

fn starts_with_nondigit(info: &Info<'_>) -> bool {
    match info.expr {
        Expr::Literal { val, .. } => val.chars().next().is_some_and(|ch| !ch.is_numeric()),
        Expr::GeneralNewline { .. } => true,
        Expr::Delegate { inner, .. } => nondigit_class(inner),
        Expr::Group(_) | Expr::AtomicGroup(_) | Expr::Repeat { lo: 1.., .. } => {
            starts_with_nondigit(&info.children[0])
        }
        Expr::Concat(_) => info
            .children
            .iter()
            .find(|child| child.max_size != 0)
            .is_some_and(starts_with_nondigit),
        Expr::Alt(_) => info.children.iter().all(starts_with_nondigit),
        _ => false,
    }
}

fn nondigit_class(pattern: &str) -> bool {
    static DIGITS: LazyLock<ClassUnicode> = LazyLock::new(|| {
        let hir = regex_syntax::Parser::new()
            .parse(r"\d")
            .expect("the Unicode digit class is a valid regex");
        let HirKind::Class(Class::Unicode(digits)) = hir.into_kind() else {
            unreachable!("the Unicode digit class translates to a Unicode class");
        };
        digits
    });
    let Ok(hir) = regex_syntax::Parser::new().parse(pattern) else {
        return false;
    };
    match hir.into_kind() {
        HirKind::Class(Class::Unicode(mut class)) => {
            class.intersect(&DIGITS);
            class.ranges().is_empty()
        }
        HirKind::Class(Class::Bytes(class)) => class
            .iter()
            .all(|range| range.end() < b'0' || range.start() > b'9'),
        HirKind::Literal(literal) => std::str::from_utf8(&literal.0)
            .is_ok_and(|value| value.chars().next().is_some_and(|ch| !ch.is_numeric())),
        _ => false,
    }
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
