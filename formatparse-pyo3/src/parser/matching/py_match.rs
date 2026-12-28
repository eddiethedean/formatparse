use crate::match_rs::{Evaluation, Match, MatchInit};
use crate::result::{ChildCaptures, ParseResult};
use crate::types::conversion::validate_alignment_precision_for_capture;
use fancy_regex::Captures;
use pyo3::prelude::*;
use pyo3::IntoPyObjectExt;
use std::collections::HashMap;

use super::{insert_bracketed_capture, CapturedMatchContext, LayoutMatch, RegexMatchContext};

pub fn match_with_captures(
    captures: &Captures<'_, str>,
    ctx: &CapturedMatchContext<'_>,
) -> PyResult<Option<Py<PyAny>>> {
    // A deferred scan must still choose the right match. Only compare repeated
    // built-in scalar captures here, never run a user converter during scanning.
    if matches!(ctx.evaluation, Evaluation::Deferred(_)) {
        for &(first, next) in &ctx.fields.repeated_fields {
            let spec = &ctx.fields.field_specs[first];
            if ctx
                .custom_converters
                .contains_key(crate::types::conversion::converter_key(spec))
            {
                continue;
            }
            let Some(a) = ctx.fields.capture(captures, first) else {
                continue;
            };
            let Some(b) = ctx.fields.capture(captures, next) else {
                continue;
            };
            use crate::parser::raw_match::convert_value_raw;
            if let (Ok(left), Ok(right)) = (
                convert_value_raw(spec, a.as_str()),
                convert_value_raw(&ctx.fields.field_specs[next], b.as_str()),
            ) {
                if matches!(super::raw::values_equal(&left, &right), Ok(false)) {
                    return Ok(None);
                }
            }
        }
    }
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
        LayoutMatch::EmptyDefaultStrings => {
            materialize(&selected, (0, 0), |i| (!omitted(i)).then_some(("", 0)))
        }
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
    let mut children = ChildCaptures::new();
    let mut field_spans: HashMap<String, (usize, usize)> = HashMap::with_capacity(count);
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
        // Repeated dates span all their fragments. Other repeated fields
        // report the last occurrence, even when their converted values agree.
        if fields.strftime_leader[i].is_some_and(|leader| leader != i) {
            if let Some(span) = field_spans.get_mut(&key) {
                span.1 = end;
            }
            continue;
        }
        field_spans.insert(key, (start, end));
        if name.is_none() {
            position += 1;
        }
        if matches!(ctx.evaluation, Evaluation::Deferred(_)) {
            continue;
        }
        let converted = if let Some(leader) = fields.strftime_leader[i] {
            fields.merged_datetime(py, leader, |j| capture(j).map(|(text, _)| text))?
        } else {
            if !validate_alignment_precision_for_capture(spec, text) {
                return Ok(None);
            }
            fields.convert_capture(
                py,
                i,
                fixed.len(),
                text,
                ctx.custom_converters,
                &mut children,
            )?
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
            if !super::repeated_equal(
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
