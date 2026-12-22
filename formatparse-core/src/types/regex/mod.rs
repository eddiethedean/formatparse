//! Regex generation from field specifications.

mod custom;
mod datetime_fragment;
mod helpers;
mod numeric;
mod string;
#[cfg(test)]
mod tests;

pub(crate) use datetime_fragment::{
    embedded_global_datetime, embedded_offset_guard, global_datetime_pattern, OffsetEndGuard,
};
pub use helpers::strftime_to_regex;

use crate::types::definitions::{FieldSpec, FieldType};
use fancy_regex::Expr;
use std::collections::HashMap;

#[derive(Clone, Default)]
pub(crate) struct OffsetSuffixField {
    bare: Option<String>,
    after_complete_offset: Option<String>,
    captures: usize,
    subroutine_prefix: Option<String>,
    variable_width: bool,
    explicit_delimiter: bool,
}

#[derive(Clone)]
pub(crate) enum OffsetSuffixPart {
    EnclosingCapture,
    OptionalWhitespace,
    Field(OffsetSuffixField),
}

#[derive(Clone)]
pub(crate) enum OffsetBoundary {
    End,
    Strict,
    Literal(String),
    BoundedFields {
        fields: Vec<OffsetSuffixPart>,
        literal: Option<String>,
        following_field: bool,
        terminal: bool,
    },
}

impl OffsetBoundary {
    fn terminal_parts(&self) -> Option<&[OffsetSuffixPart]> {
        let Self::BoundedFields {
            fields,
            terminal: true,
            ..
        } = self
        else {
            return None;
        };
        Some(fields)
    }

    pub(crate) fn terminal_capture_distance(&self) -> Option<usize> {
        let mut distance = 1;
        let mut explicit_delimiter = false;
        for part in self.terminal_parts()? {
            match part {
                OffsetSuffixPart::EnclosingCapture => distance += 1,
                OffsetSuffixPart::OptionalWhitespace => {}
                OffsetSuffixPart::Field(field) => {
                    distance += 1 + field.captures;
                    explicit_delimiter = field.explicit_delimiter;
                }
            }
        }
        (!explicit_delimiter).then_some(distance)
    }

    pub(crate) fn end_marker_distance(&self) -> Option<usize> {
        if self
            .terminal_parts()?
            .iter()
            .any(|part| matches!(part, OffsetSuffixPart::Field(field) if field.variable_width))
        {
            self.terminal_capture_distance()
        } else {
            None
        }
    }
}

impl FieldSpec {
    /// Count groups in an embedded fragment that can refer to later fields.
    pub fn compiled_capture_count(&self) -> Option<usize> {
        fn groups(expr: &Expr) -> usize {
            usize::from(matches!(expr, Expr::Group(_)))
                + expr.children_iter().map(groups).sum::<usize>()
        }

        self.nested_regex_body.as_ref().map(|body| {
            Expr::parse_tree(body)
                .map(|tree| groups(&tree.expr))
                .unwrap_or(usize::MAX)
        })
    }

    /// A bounded field body that can begin inside a digit run following an offset.
    pub(crate) fn bounded_offset_suffix(
        &self,
        custom_patterns: &HashMap<String, String>,
        next_field_is_greedy: Option<bool>,
    ) -> Option<OffsetSuffixField> {
        match &self.field_type {
            FieldType::String | FieldType::Multiline | FieldType::IndentBlock => {
                let width = self
                    .precision
                    .or_else(|| self.width.filter(|_| next_field_is_greedy == Some(false)))?;
                (width > 0).then(|| OffsetSuffixField {
                    bare: Some(string::pattern(self, next_field_is_greedy, false)),
                    ..OffsetSuffixField::default()
                })
            }
            FieldType::DateTimeStrftime => {
                custom::bounded_offset_suffix(&strftime_to_regex(self.strftime_format.as_deref()?))
            }
            // These formats have a bounded initial digit run followed by a
            // required separator, even if the rest allows variable padding.
            FieldType::DateTimeISO
            | FieldType::DateTimeTime
            | FieldType::DateTimeUS
            | FieldType::DateTimeHTTP => Some(OffsetSuffixField {
                bare: Some(datetime_fragment::pattern(self, OffsetBoundary::Strict)),
                variable_width: true,
                ..OffsetSuffixField::default()
            }),
            FieldType::Integer => numeric::bounded_offset_suffix(self),
            FieldType::Custom(name) => custom::bounded_offset_suffix(custom_patterns.get(name)?),
            _ => None,
        }
    }

    /// `allow_empty_delimited`: for default unconstrained string fields only (no width,
    /// precision, alignment), use `.*?` instead of `.+?` so an empty capture is allowed when
    /// the field is delimited by pattern literals (formatparse#83 / parse#136 remainder).
    pub fn to_regex_pattern(
        &self,
        custom_patterns: &HashMap<String, String>,
        next_field_is_greedy: Option<bool>,
        allow_empty_delimited: bool,
    ) -> String {
        self.to_regex_pattern_with_context(
            custom_patterns,
            next_field_is_greedy,
            allow_empty_delimited,
            OffsetBoundary::Strict,
        )
    }

    pub(crate) fn to_regex_pattern_with_context(
        &self,
        custom_patterns: &HashMap<String, String>,
        next_field_is_greedy: Option<bool>,
        allow_empty_delimited: bool,
        offset_boundary: OffsetBoundary,
    ) -> String {
        match &self.field_type {
            FieldType::String | FieldType::Multiline | FieldType::IndentBlock => {
                string::pattern(self, next_field_is_greedy, allow_empty_delimited)
            }
            FieldType::Integer
            | FieldType::Float
            | FieldType::Letters
            | FieldType::Word
            | FieldType::NonLetters
            | FieldType::NonWhitespace
            | FieldType::NonDigits
            | FieldType::NumberWithThousands
            | FieldType::Scientific
            | FieldType::GeneralNumber
            | FieldType::Percentage => numeric::pattern(self),
            FieldType::DateTimeISO
            | FieldType::DateTimeRFC2822
            | FieldType::DateTimeGlobal
            | FieldType::DateTimeUS
            | FieldType::DateTimeCtime
            | FieldType::DateTimeHTTP
            | FieldType::DateTimeTime
            | FieldType::DateTimeSystem
            | FieldType::DateTimeStrftime => datetime_fragment::pattern(self, offset_boundary),
            FieldType::BracedContent
            | FieldType::Nested
            | FieldType::Boolean
            | FieldType::Custom(_) => custom::pattern(self, custom_patterns),
        }
    }
}
