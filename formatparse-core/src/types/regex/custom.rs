//! Regex patterns for custom field types.

use super::OffsetSuffixField;
use crate::types::definitions::{FieldSpec, FieldType};
use fancy_regex::internal::{
    analyze, AnalyzeContext, FLAG_IGNORE_NUMBERED_GROUPS_WHEN_NAMED_GROUPS_EXIST, FLAG_UNICODE,
};
use fancy_regex::Expr;
use regex_syntax::ast::{Ast, Flags, GroupKind};
use std::collections::HashMap;

/// A custom suffix can delimit an offset when its regex consumes a bounded,
/// nonempty span. The lookahead must leave capture groups to the actual field.
pub(super) fn bounded_offset_suffix(pattern: &str) -> Option<OffsetSuffixField> {
    let bare = match regex_syntax::ast::parse::Parser::new().parse(pattern) {
        Ok(ast) => regular_offset_suffix(pattern, ast)?,
        Err(_) => fancy_offset_suffix(pattern)?,
    };
    Some(OffsetSuffixField {
        bare: Some(bare),
        after_complete_offset: None,
    })
}

fn regular_offset_suffix(pattern: &str, mut ast: Ast) -> Option<String> {
    let hir = regex_syntax::hir::translate::Translator::new()
        .translate(pattern, &ast)
        .ok()?;
    if hir.properties().minimum_len()? == 0 {
        return None;
    }
    hir.properties().maximum_len()?;
    remove_captures(&mut ast);
    Some(format!("(?:{ast})"))
}

/// Reuse bounded fancy syntax without captures. Otherwise use the engine's
/// width bounds and let the actual field check its captures and backreferences.
fn fancy_offset_suffix(pattern: &str) -> Option<String> {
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
    if info.min_size == 0 || info.max_size == usize::MAX {
        return None;
    }
    if info.start_group() == info.end_group() {
        Some(format!("(?:{pattern})"))
    } else if info.min_size == info.max_size {
        Some(format!(r"[\s\S]{{{}}}", info.min_size))
    } else {
        Some(format!(r"[\s\S]{{{},{}}}", info.min_size, info.max_size))
    }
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

fn remove_captures(ast: &mut Ast) {
    match ast {
        Ast::Group(group) => {
            if group.is_capturing() {
                group.kind = GroupKind::NonCapturing(Flags {
                    span: group.span,
                    items: Vec::new(),
                });
            }
            remove_captures(&mut group.ast);
        }
        Ast::Repetition(repetition) => remove_captures(&mut repetition.ast),
        Ast::Alternation(alternation) => alternation.asts.iter_mut().for_each(remove_captures),
        Ast::Concat(concat) => concat.asts.iter_mut().for_each(remove_captures),
        _ => {}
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
