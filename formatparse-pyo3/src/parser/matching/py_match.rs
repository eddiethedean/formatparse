use crate::match_rs::{Evaluation, Match, MatchInit};
use crate::result::{ChildCaptures, ParseResult};
use crate::types::builtin_convert::parse_integer_text;
use crate::types::conversion::validate_alignment_precision_for_capture;
use fancy_regex::Captures;
use formatparse_core::FieldType;
use pyo3::prelude::*;
use pyo3::IntoPyObjectExt;
use std::collections::HashMap;

use super::{insert_bracketed_capture, CapturedMatchContext, LayoutMatch, RegexMatchContext};

pub fn match_with_captures(
    captures: &Captures<'_, str>,
    ctx: &CapturedMatchContext<'_>,
) -> PyResult<Option<Py<PyAny>>> {
    let full = captures.get(0).ok_or_else(|| {
        pyo3::exceptions::PyRuntimeError::new_err("regex match missing capture group 0")
    })?;
    materialize(ctx, (full.start(), full.end()), |i| {
        let cap = ctx.fields.capture(captures, i)?;
        Some((cap.as_str(), cap.start()))
    })
}

/// Materialize a selected layout, using the same captures in both evaluation modes.
pub fn match_layout(
    matched: LayoutMatch<'_>,
    ctx: &RegexMatchContext<'_>,
) -> PyResult<Option<Py<PyAny>>> {
    if let Some(optional) = ctx.optional {
        if let LayoutMatch::Regex(captures) = &matched {
            if !optional.accepts(captures, ctx)? {
                return Ok(None);
            }
        }
        if matches!(ctx.evaluation, Evaluation::Deferred(_)) && optional.has_repeated_names() {
            return Ok(Some(
                ctx.evaluation.wrap(ctx.py, Match::deferred_layouts(ctx))?,
            ));
        }
    }

    let fields = ctx.fields;
    let selected = CapturedMatchContext {
        pattern: &ctx.original.pattern,
        case_sensitive: ctx.case_sensitive,
        fields,
        py: ctx.py,
        custom_converters: ctx.custom_converters,
        evaluation: ctx.evaluation,
    };
    let omitted = |i| {
        ctx.optional
            .is_some_and(|opt| opt.contains(&fields.field_names[i]))
    };
    match matched {
        LayoutMatch::Direct(range) => {
            let text = &ctx.string[range.clone()];
            materialize(&selected, (0, ctx.string.len()), |i| {
                (!(text.is_empty() && omitted(i))).then_some((text, range.start))
            })
        }
        LayoutMatch::DirectPair(ranges) => materialize(&selected, (0, ctx.string.len()), |i| {
            let range = ranges.get(i)?;
            Some((&ctx.string[range.clone()], range.start))
        }),
        LayoutMatch::Regex(captures) => {
            let full = captures.get(0).ok_or_else(|| {
                pyo3::exceptions::PyRuntimeError::new_err("regex match missing capture group 0")
            })?;
            let end = if ctx.capture_remainder {
                ctx.string.len()
            } else {
                full.end()
            };
            materialize(&selected, (full.start(), end), |i| {
                let cap = fields.capture(&captures, i)?;
                let text = if ctx.capture_remainder && i + 1 == fields.field_count {
                    &ctx.string[cap.start()..]
                } else {
                    cap.as_str()
                };
                if text.is_empty() && omitted(i) {
                    return None;
                }
                Some((text, cap.start()))
            })
        }
    }
}

/// Each capture is the original substring and its byte offset. Keep it intact
/// until conversion so child parsers see the same input in both evaluation modes.
fn materialize<'a>(
    ctx: &CapturedMatchContext<'_>,
    span: (usize, usize),
    capture: impl Fn(usize) -> Option<(&'a str, usize)>,
) -> PyResult<Option<Py<PyAny>>> {
    let fields = ctx.fields;
    let py = ctx.py;
    let count = fields.field_count;
    let mut saved =
        (matches!(ctx.evaluation, Evaluation::Deferred(_))).then(|| Vec::with_capacity(count));
    let mut fixed = Vec::new();
    let mut named: HashMap<String, Py<PyAny>> = HashMap::new();
    // Compare a leading pair before allocating spans or Python values.
    // Restrict this to the first two fields to preserve conversion order.
    let mut converted_prefix = 0;
    if fields.repeated_fields.first() == Some(&(0, 1))
        && matches!(ctx.evaluation, Evaluation::Eager(_))
        && ctx.custom_converters.is_empty()
        && !fields.has_nested_dict_fields[0]
    {
        let integer = |i: usize| {
            let spec = &fields.field_specs[i];
            if !matches!(spec.field_type, FieldType::Integer) {
                return None;
            }
            parse_integer_text(spec, capture(i)?.0).ok()
        };
        // Missing captures and conversion errors take the ordinary path.
        if let (Some(a), Some(b), Some(name)) = (integer(0), integer(1), &fields.field_names[0]) {
            if a != b {
                return Ok(None);
            }
            named.insert(name.clone(), a.into_py_any(py)?);
            converted_prefix = 2;
        }
    }

    let mut children = ChildCaptures::new();
    let mut field_spans = crate::field_spans::FieldSpans::with_capacity(count);
    let mut position = 0;

    for (i, spec) in fields.field_specs.iter().enumerate() {
        let captured = capture(i);
        if let Some(saved) = &mut saved {
            saved.push(captured.map(|(text, _)| text.to_owned()));
        }
        let Some((text, start)) = captured else {
            continue;
        };
        let end = start + text.len();
        let name = &fields.field_names[i];
        let key = name.clone().unwrap_or_else(|| position.to_string());
        let date_fragment = fields.strftime_leader[i].is_some_and(|leader| leader != i);
        field_spans.record(key, (start, end), date_fragment);
        if date_fragment || i < converted_prefix {
            continue;
        }
        if name.is_none() {
            position += 1;
        }
        if matches!(ctx.evaluation, Evaluation::Deferred(_)) {
            continue;
        }
        let converted = if let Some(leader) = fields.strftime_leader[i] {
            fields
                .merged_datetime(py, leader, |j| capture(j).map(|(text, _)| text))
                .inspect_err(|_| {
                    // The conversion uses disjoint fragments of a named field.
                    ctx.conversion_failed(i, fixed.len(), None);
                })?
        } else {
            if !validate_alignment_precision_for_capture(spec, text) {
                return Ok(None);
            }
            ctx.convert_capture(i, fixed.len(), text, start, &mut children)?
        };
        let Some(value) = converted else {
            return Ok(None);
        };
        let Some(name) = name else {
            fixed.push(value);
            continue;
        };
        if fields.has_nested_dict_fields[i] {
            if !insert_bracketed_capture(
                &mut named,
                name,
                value,
                py,
                super::builtin_float(spec, ctx.custom_converters),
            )? {
                return Ok(None);
            }
        } else if let Some(existing) = named.get(name) {
            if !ParseResult::capture_values_equal(
                py,
                existing,
                &value,
                super::builtin_float(spec, ctx.custom_converters),
            )? {
                return Ok(None);
            }
        } else {
            named.insert(name.clone(), value);
        }
    }

    if let Some(captures) = saved {
        let raw = Match::new(MatchInit {
            pattern: ctx.pattern.to_owned(),
            case_sensitive: ctx.case_sensitive,
            fields: fields.clone(),
            captures,
            span,
            field_spans,
        });
        Ok(Some(ctx.evaluation.wrap(py, raw)?))
    } else {
        let result =
            ParseResult::new_with_spans(fixed, named, span, field_spans).with_children(children);
        Ok(Some(Py::new(py, result)?.into_py_any(py)?))
    }
}
