//! Input checks shared by compiled parsers.
use formatparse_core::parser::validate_input_length;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::PyString;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

#[inline]
fn contains_null(bytes: &[u8]) -> bool {
    // We only need to know whether a zero exists, not its position. On
    // AArch64 LLVM can reduce full blocks with vector unsigned minima.
    // Check once per KiB so a null near the start still stops the scan.
    #[cfg(target_arch = "aarch64")]
    let bytes = {
        let mut blocks = bytes.chunks_exact(1024);
        if blocks.any(|block| block.iter().copied().fold(u8::MAX, u8::min) == 0) {
            return true;
        }
        blocks.remainder()
    };
    memchr::memchr(0, bytes).is_some()
}

#[inline]
pub(super) fn validate_input(string: &str) -> PyResult<()> {
    validate_input_length(string).map_err(PyValueError::new_err)?;
    if contains_null(string.as_bytes()) {
        return Err(PyValueError::new_err("Input string contains null byte"));
    }
    Ok(())
}

/// One entry per Python parser. Clones and the pattern LRU never share inputs.
#[derive(Default)]
pub(super) struct InputValidation {
    last_seen: AtomicUsize,
    validated: Mutex<Option<Py<PyString>>>,
}

impl InputValidation {
    #[inline]
    pub(super) fn check<'a>(&self, row: &'a Bound<'_, PyString>) -> PyResult<&'a str> {
        let text = row.to_str()?;
        // Short rows are cheap to scan. Bound retention for larger inputs.
        if (1024..=64 * 1024).contains(&text.len()) {
            // Distinct live rows usually avoid the lock. The allocator can
            // reuse a temporary's address, so even a one-off row can enter
            // the cache. The hint alone never skips validation.
            let address = row.as_ptr() as usize;
            if self.last_seen.load(Ordering::Relaxed) != address {
                self.last_seen.store(address, Ordering::Relaxed);
            } else if row.is_exact_instance_of::<PyString>() {
                if let Ok(mut last) = self.validated.try_lock() {
                    // Only identity with a live, immutable str proves the
                    // entire input has already passed both checks.
                    if !last.as_ref().is_some_and(|s| row.is(s)) {
                        validate_input(text)?;
                        *last = Some(row.clone().unbind());
                    }
                    return Ok(text);
                }
            }
        }
        validate_input(text)?;
        Ok(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nulls_in_full_blocks_and_remainder() {
        for size in [1023, 1024, 1025, 2055] {
            let mut bytes = vec![255; size];
            assert!(!contains_null(&bytes));
            for i in 0..size {
                bytes[i] = 0;
                assert!(contains_null(&bytes), "missed byte {i} of {size}");
                bytes[i] = 255;
            }
        }
    }

    #[test]
    fn retention_requires_a_bounded_string_and_a_matching_hint() {
        Python::initialize();
        Python::attach(|py| {
            let cache = InputValidation::default();
            for size in [1023, 65537] {
                let row = PyString::new(py, &"a".repeat(size));
                for _ in 0..3 {
                    cache.check(&row).unwrap();
                }
                assert!(cache.validated.lock().unwrap().is_none());
            }
            let row = PyString::new(py, &"a".repeat(4096));
            cache.check(&row).unwrap();
            assert!(cache.validated.lock().unwrap().is_none());
            cache.check(&row).unwrap();
            assert!(row.is(cache.validated.lock().unwrap().as_ref().unwrap()));
        });
    }

    #[test]
    fn reused_address_can_admit_a_new_row_only_after_validation() {
        Python::initialize();
        Python::attach(|py| {
            let cache = InputValidation::default();
            let row = PyString::new(py, &"a".repeat(4096));
            // Simulate reuse of a released temporary's address without
            // depending on the allocator returning the same address twice.
            cache
                .last_seen
                .store(row.as_ptr() as usize, Ordering::Relaxed);
            cache.check(&row).unwrap();
            assert!(row.is(cache.validated.lock().unwrap().as_ref().unwrap()));

            let bad = PyString::new(py, &("a".repeat(4095) + "\0"));
            cache
                .last_seen
                .store(bad.as_ptr() as usize, Ordering::Relaxed);
            // Both the busy and available paths must reject the late null
            // without displacing the previously validated string.
            let held = cache.validated.lock().unwrap();
            assert!(cache.check(&bad).is_err());
            drop(held);
            assert!(cache.check(&bad).is_err());
            assert!(row.is(cache.validated.lock().unwrap().as_ref().unwrap()));
        });
    }
}
