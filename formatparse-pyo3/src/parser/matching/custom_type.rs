use crate::error;
use formatparse_core::{count_capturing_groups, FieldSpec, FieldType};
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use std::collections::{BTreeMap, HashMap};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum GroupCount {
    Missing,
    Invalid,
    Declared(i64),
}

impl GroupCount {
    pub(crate) fn read(converter: &Bound<'_, PyAny>) -> Self {
        match converter.getattr("regex_group_count") {
            Ok(value) => value.extract::<i64>().map_or(Self::Invalid, Self::Declared),
            Err(_) => Self::Missing,
        }
    }

    fn validate(self, name: &str, actual: usize) -> PyResult<()> {
        match self {
            Self::Declared(n) if n < 0 => Err(PyValueError::new_err(format!(
                "regex_group_count must be >= 0, got {n}"
            ))),
            Self::Declared(0) if actual > 0 => Err(PyValueError::new_err(format!(
                "Custom type '{name}' pattern has {actual} capturing groups but regex_group_count is 0"
            ))),
            Self::Declared(n) if n > actual as i64 => {
                Err(error::regex_group_index_error(name, actual, n))
            }
            Self::Missing | Self::Invalid if actual > 0 => {
                let reason = if self == Self::Missing { "not set" } else { "None" };
                Err(error::custom_type_error(
                    name,
                    &format!("pattern has {actual} capturing groups but regex_group_count is {reason}"),
                ))
            }
            _ => Ok(()),
        }
    }
}

/// Validate the declared count against the frozen converter fragment. A
/// context-specific body can have a different number of groups after embedding.
pub(crate) fn field_capture_count(
    spec: &FieldSpec,
    patterns: &HashMap<String, String>,
    declarations: Option<&BTreeMap<String, GroupCount>>,
) -> PyResult<usize> {
    let mut groups = 0;
    if let FieldType::Custom(name) = &spec.field_type {
        if let Some(pattern) = patterns.get(name) {
            groups = count_capturing_groups(pattern);
            if let Some(declared) = declarations.and_then(|counts| counts.get(name)) {
                declared.validate(name, groups)?;
            }
        }
    }
    Ok(spec.compiled_capture_count().unwrap_or(groups))
}
