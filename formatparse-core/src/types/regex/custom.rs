//! Regex patterns for custom field types.

use super::OffsetSuffixField;
use crate::types::definitions::{FieldSpec, FieldType};
use regex_syntax::ast::{Ast, Flags, GroupKind};
use std::collections::HashMap;

/// A custom suffix can delimit an offset when its regex consumes a bounded,
/// nonempty span. The lookahead must leave capture groups to the actual field.
pub(super) fn bounded_offset_suffix(pattern: &str) -> Option<OffsetSuffixField> {
    let mut ast = regex_syntax::ast::parse::Parser::new()
        .parse(pattern)
        .ok()?;
    let hir = regex_syntax::hir::translate::Translator::new()
        .translate(pattern, &ast)
        .ok()?;
    if hir.properties().minimum_len()? == 0 {
        return None;
    }
    hir.properties().maximum_len()?;
    remove_captures(&mut ast);
    Some(OffsetSuffixField {
        bare: Some(format!("(?:{ast})")),
        after_complete_offset: None,
    })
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
