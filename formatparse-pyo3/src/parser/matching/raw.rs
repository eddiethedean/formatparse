use crate::parser::raw_match::{RawMatchData, RawValue};
use fancy_regex::Captures;
use formatparse_core::FieldType;

use crate::parser::format_parser::CompiledFields;

pub fn match_with_captures_raw(
    captures: &Captures<'_, str>,
    fields: &CompiledFields,
    case_sensitive: bool,
) -> Result<Option<RawMatchData>, String> {
    let field_specs = &fields.field_specs;
    let field_names = &fields.field_names;
    let has_nested_dict_fields = &fields.has_nested_dict_fields;

    let full_match = captures
        .get(0)
        .ok_or_else(|| "regex match missing capture group 0".to_string())?;
    let start = full_match.start();
    let end = full_match.end();

    let field_count = field_specs.len();
    let mut raw_data = RawMatchData::with_capacity(field_count);
    raw_data.span = (start, end);

    for (i, spec) in field_specs.iter().enumerate() {
        if matches!(spec.field_type, FieldType::Nested) {
            return Err("Nested format fields require Python conversion".to_string());
        }

        if let Some(cap) = fields.capture(captures, i) {
            let value_str = cap.as_str();
            let field_start = cap.start();
            let field_end = cap.end();

            if !crate::types::conversion::validate_alignment_precision_for_capture(
                spec,
                value_str,
                case_sensitive,
            ) {
                return Ok(None);
            }

            // Try to convert to raw value (fails for custom types and datetime)
            match crate::parser::raw_match::convert_value_raw(spec, value_str, case_sensitive) {
                Ok(raw_value) => {
                    if let Some(ref original_name) = field_names[i] {
                        // Check for repeated field names
                        if has_nested_dict_fields.get(i).copied().unwrap_or(false) {
                            // Nested dict fields require Python conversion (complex dict structure)
                            return Err("Nested dict fields require Python conversion".to_string());
                        } else {
                            // Regular flat field name
                            if let Some(existing) = raw_data.named.get(original_name) {
                                // Check if values match (for repeated names)
                                if !values_equal(existing, &raw_value)? {
                                    return Ok(None); // Values don't match
                                }
                            } else {
                                raw_data.named.insert(original_name.clone(), raw_value);
                            }
                        }
                        raw_data.field_spans.record(
                            original_name.clone(),
                            (field_start, field_end),
                            false,
                        );
                    } else {
                        raw_data.field_spans.record(
                            raw_data.fixed.len().to_string(),
                            (field_start, field_end),
                            false,
                        );
                        raw_data.fixed.push(raw_value);
                    }
                }
                Err(_) => {
                    // Type requires Python conversion (custom or datetime)
                    return Err("Type requires Python conversion".to_string());
                }
            }
        }
    }

    Ok(Some(raw_data))
}

/// Compare two RawValues for equality
pub(crate) fn values_equal(a: &RawValue, b: &RawValue) -> Result<bool, String> {
    Ok(match (a, b) {
        (RawValue::String(s1), RawValue::String(s2)) => s1 == s2,
        (RawValue::Integer(n1), RawValue::Integer(n2)) => n1 == n2,
        (RawValue::Float(f1), RawValue::Float(f2)) => f1 == f2 || super::same_nan(*f1, *f2),
        // General numbers can produce either int or float. Use Python's
        // exact mixed comparison, including integers above 2**53.
        (RawValue::Integer(_), RawValue::Float(_))
        | (RawValue::Float(_), RawValue::Integer(_))
        | (RawValue::BigInteger(..), _)
        | (_, RawValue::BigInteger(..))
        | (RawValue::Decimal(_), RawValue::Decimal(_)) => {
            return pyo3::Python::attach(|py| -> pyo3::PyResult<bool> {
                super::repeated_equal(py, &a.to_py_object(py)?, &b.to_py_object(py)?, true)
            })
            .map_err(|e| e.to_string());
        }
        (RawValue::Boolean(b1), RawValue::Boolean(b2)) => b1 == b2,
        (RawValue::None, RawValue::None) => true,
        _ => false,
    })
}
