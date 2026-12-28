use crate::match_rs::{Match, MatchInit};
use crate::result::{ChildCaptures, ParseResult};
use crate::types::conversion::validate_alignment_precision_for_capture;
use fancy_regex::Captures;
use pyo3::prelude::*;
use pyo3::IntoPyObjectExt;
use std::collections::HashMap;

use super::nested_dict::{get_nested_dict_value, insert_nested_dict};
use super::{CapturedMatchContext, LayoutMatch, RegexMatchContext};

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
        if !ctx.evaluate_result && optional.has_repeated_names() {
            return Ok(Some(
                Py::new(ctx.py, Match::deferred_layouts(ctx))?.into_py_any(ctx.py)?,
            ));
        }
    }

    let fields = ctx.fields;
    let selected = CapturedMatchContext {
        pattern: &ctx.original.pattern,
        fields,
        py: ctx.py,
        custom_converters: ctx.custom_converters,
        evaluate_result: ctx.evaluate_result,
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
    let mut saved = (!ctx.evaluate_result).then(|| Vec::with_capacity(count));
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
        if !ctx.evaluate_result {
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
            let path = crate::parser::parse_field_path(name);
            if let Some(existing) = get_nested_dict_value(&named, &path, py)? {
                if !existing.bind(py).eq(value.bind(py))? {
                    return Ok(None);
                }
            }
            insert_nested_dict(&mut named, &path, value, py)?;
        } else if let Some(existing) = named.get(name) {
            if !existing.bind(py).eq(value.bind(py))? {
                return Ok(None);
            }
        } else {
            named.insert(name.clone(), value);
        }
    }

    if let Some(captures) = saved {
        let raw = Match::new(
            MatchInit {
                pattern: ctx.pattern.to_owned(),
                fields: fields.clone(),
                captures,
                span,
                field_spans,
            },
            py,
            ctx.custom_converters,
        );
        Ok(Some(Py::new(py, raw)?.into_py_any(py)?))
    } else {
        let result =
            ParseResult::new_with_spans(fixed, named, span, field_spans).with_children(children);
        Ok(Some(Py::new(py, result)?.into_py_any(py)?))
    }
}
