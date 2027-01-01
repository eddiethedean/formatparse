use pyo3::prelude::*;
use pyo3::types::PyDict;
use pyo3::IntoPyObjectExt;
use std::collections::HashMap;

fn get_nested_dict_value(
    named: &HashMap<String, Py<PyAny>>,
    path: &[String],
    py: Python,
) -> PyResult<Option<Py<PyAny>>> {
    if path.is_empty() {
        return Ok(None);
    }

    if path.len() == 1 {
        // Simple case - just get directly
        return Ok(named.get(&path[0]).map(|obj| obj.clone_ref(py)));
    }

    // Navigate through nested dicts
    let first_key = &path[0];
    let mut current_obj: Py<PyAny> = match named.get(first_key) {
        Some(v) => v.clone_ref(py),
        None => return Ok(None),
    };

    for key in path.iter().skip(1) {
        let current_dict = match current_obj.bind(py).cast::<PyDict>() {
            Ok(d) => d,
            Err(_) => return Ok(None), // Not a dict, path doesn't exist
        };

        match current_dict.get_item(key.as_str())? {
            Some(v) => {
                // Get the Py<PyAny> to continue navigation
                current_obj = v.into();
            }
            None => return Ok(None), // Path doesn't exist
        }
    }

    Ok(Some(current_obj))
}

/// Bracket aliases share a dictionary path. Compare converted values before
/// writing so a repeated capture cannot silently replace a conflicting value.
pub(crate) fn insert_bracketed_capture(
    named: &mut HashMap<String, Py<PyAny>>,
    name: &str,
    value: Py<PyAny>,
    py: Python<'_>,
    builtin_float: bool,
) -> PyResult<bool> {
    let path = crate::parser::parse_field_path(name);
    if let Some(existing) = get_nested_dict_value(named, &path, py)? {
        let equal =
            crate::result::ParseResult::capture_values_equal(py, &existing, &value, builtin_float)?;
        // As with flat numeric fields, preserve the first sign and scale.
        // Child results still follow the last capture for path spans.
        if !equal || builtin_float {
            return Ok(equal);
        }
    }
    insert_nested_dict(named, &path, value, py)
}

fn insert_nested_dict(
    named: &mut HashMap<String, Py<PyAny>>,
    path: &[String],
    value: Py<PyAny>,
    py: Python,
) -> PyResult<bool> {
    if path.is_empty() {
        return Ok(true);
    }

    if path.len() == 1 {
        // Simple case - just insert directly
        named.insert(path[0].clone(), value);
        return Ok(true);
    }

    // Need to create nested dicts
    let first_key = &path[0];

    // Get or create the top-level dict
    let top_dict = if let Some(existing) = named.get(first_key) {
        let Ok(dict) = existing.bind(py).cast::<PyDict>() else {
            return Ok(false);
        };
        dict.clone()
    } else {
        let new_dict = PyDict::new(py);
        let new_dict_obj = new_dict.clone().into_py_any(py)?;
        named.insert(first_key.clone(), new_dict_obj);
        new_dict
    };

    // Navigate/create nested dicts
    let mut current_dict = top_dict;
    for key in path.iter().skip(1).take(path.len() - 2) {
        let nested_dict = if let Some(existing) = current_dict.get_item(key.as_str())? {
            let Ok(dict) = existing.cast::<PyDict>() else {
                return Ok(false);
            };
            dict.clone()
        } else {
            let new_dict = PyDict::new(py);
            let new_dict_obj = new_dict.clone().into_py_any(py)?;
            current_dict.set_item(key.as_str(), new_dict_obj)?;
            new_dict
        };
        current_dict = nested_dict;
    }

    // Set the final value
    let final_key = &path[path.len() - 1];
    current_dict.set_item(final_key.as_str(), value)?;

    Ok(true)
}

#[cfg(all(test, feature = "python-tests"))]
mod tests {
    use super::*;

    #[test]
    fn insertion_preserves_scalar_parents_at_each_depth() {
        Python::initialize();
        Python::attach(|py| {
            for (parent, child) in [("a", "a[b]"), ("a[b]", "a[b][c]")] {
                let mut named = HashMap::new();
                let path = crate::parser::parse_field_path(parent);
                let first = "first".into_py_any(py).unwrap();
                assert!(insert_nested_dict(&mut named, &path, first, py).unwrap());
                let second = "second".into_py_any(py).unwrap();
                assert!(!insert_bracketed_capture(&mut named, child, second, py, false).unwrap());
                let saved = get_nested_dict_value(&named, &path, py).unwrap().unwrap();
                assert_eq!(saved.extract::<String>(py).unwrap(), "first");
            }
        });
    }
}
