//! Reject long non-ASCII rows without encoding all of them as UTF-8.
//!
//! CPython stores these strings as 1, 2 or 4 bytes per character. Borrowing
//! a `&str` encodes the entire row and keeps the copy for the row's lifetime,
//! which dominates a miss decided by the first few characters. Here we read
//! only those characters. We still scan the whole row for anything that the
//! ordinary path reports as an error. Any doubt falls back to that path.
use formatparse_core::parser::MAX_INPUT_LENGTH;
use pyo3::prelude::*;
use pyo3::types::PyString;

/// Encoding shorter rows costs about as much as the checks here.
const MIN_CHARS: usize = 512;

pub(super) struct Unencoded<'a> {
    row: &'a Bound<'a, PyString>,
    len: usize,
}

impl<'a> Unencoded<'a> {
    /// Cheap admission only. Call [`Self::has_valid_text`] before relying on
    /// a rejection.
    #[inline]
    pub(super) fn new(row: &'a Bound<'a, PyString>) -> Option<Self> {
        let len = imp::len(row);
        // At most four bytes per character, so the row is within the limit
        // on UTF-8 bytes without counting them.
        if !(MIN_CHARS..=MAX_INPUT_LENGTH / 4).contains(&len)
            || !row.is_exact_instance_of::<PyString>()
            || imp::is_ascii(row) != Some(false)
            || imp::seen_before(row, len)
        {
            return None;
        }
        Some(Self { row, len })
    }

    pub(super) fn len(&self) -> usize {
        self.len
    }

    /// `None` past the end and for lone surrogates.
    pub(super) fn char_at(&self, index: usize) -> Option<char> {
        (index < self.len)
            .then(|| imp::read(self.row, index))
            .and_then(char::from_u32)
    }

    /// Whether the row has no null and no lone surrogate. Returns false when
    /// the ordinary path should decide, either because it has an error to
    /// report or because it would be faster.
    pub(super) fn has_valid_text(&self) -> bool {
        imp::has_valid_text(self.row, self.len) == Some(true)
    }
}

// Other interpreters have a different string layout and C API.
#[cfg(any(PyPy, GraalPy))]
mod imp {
    use super::*;

    pub(super) fn len(_: &Bound<'_, PyString>) -> usize {
        0
    }
    pub(super) fn is_ascii(_: &Bound<'_, PyString>) -> Option<bool> {
        None
    }
    pub(super) fn read(_: &Bound<'_, PyString>, _: usize) -> u32 {
        0
    }
    pub(super) fn seen_before(_: &Bound<'_, PyString>, _: usize) -> bool {
        true
    }
    pub(super) fn has_valid_text(_: &Bound<'_, PyString>, _: usize) -> Option<bool> {
        None
    }
}

// Only the stable ABI is used, since one wheel serves every CPython version.
#[cfg(not(any(PyPy, GraalPy)))]
mod imp {
    use super::*;
    use pyo3::ffi;
    use pyo3::sync::PyOnceLock;
    use pyo3::types::PyBool;
    use std::sync::atomic::{AtomicU64, Ordering};

    #[inline]
    pub(super) fn len(row: &Bound<'_, PyString>) -> usize {
        // SAFETY: `row` is a str, for which this cannot fail.
        unsafe { ffi::PyUnicode_GetLength(row.as_ptr()) as usize }
    }

    #[inline]
    pub(super) fn read(row: &Bound<'_, PyString>, index: usize) -> u32 {
        // SAFETY: `row` is a str and the caller checked the index.
        unsafe { ffi::PyUnicode_ReadChar(row.as_ptr(), index as ffi::Py_ssize_t) }
    }

    /// `str` methods without arguments that read the string header. Calling
    /// their C functions avoids a method lookup on every row.
    struct Header {
        isascii: ffi::PyCFunction,
        sizeof: ffi::PyCFunction,
        /// Bytes used by a compact non-ASCII string besides its characters.
        overhead: usize,
    }

    impl Header {
        fn get(py: Python<'_>) -> Option<&'static Self> {
            static HEADER: PyOnceLock<Option<Header>> = PyOnceLock::new();
            HEADER
                .get_or_init(py, || Self::load(py).ok().flatten())
                .as_ref()
        }

        fn load(py: Python<'_>) -> PyResult<Option<Self>> {
            let bound = PyString::new(py, "");
            let method = |name| -> PyResult<Option<ffi::PyCFunction>> {
                let method = bound.getattr(name)?;
                // SAFETY: both getters raise SystemError for other objects.
                let (function, flags) = unsafe {
                    (
                        ffi::PyCFunction_GetFunction(method.as_ptr()),
                        ffi::PyCFunction_GetFlags(method.as_ptr()),
                    )
                };
                if let Some(error) = PyErr::take(py) {
                    return Err(error);
                }
                Ok(function.filter(|_| flags == ffi::METH_NOARGS))
            };
            let (Some(isascii), Some(sizeof)) = (method("isascii")?, method("__sizeof__")?) else {
                return Ok(None);
            };
            let mut header = Self {
                isascii,
                sizeof,
                overhead: 0,
            };
            // A new two-byte string has no UTF-8 yet. It stores one extra
            // character as a terminator.
            let sample = PyString::new(py, "ĀĀ");
            header.overhead = header
                .sizeof(&sample)
                .and_then(|n| n.checked_sub(6))
                .unwrap_or(0);
            Ok((header.overhead != 0).then_some(header))
        }

        /// SAFETY: `function` must be a METH_NOARGS method of `str`.
        unsafe fn call<'py>(
            function: ffi::PyCFunction,
            row: &Bound<'py, PyString>,
        ) -> Option<Bound<'py, PyAny>> {
            Bound::from_owned_ptr_or_err(row.py(), function(row.as_ptr(), std::ptr::null_mut()))
                .ok()
        }

        #[inline]
        fn is_ascii(&self, row: &Bound<'_, PyString>) -> Option<bool> {
            // SAFETY: `load` checked the calling convention.
            let result = unsafe { Self::call(self.isascii, row) }?;
            Some(result.is(PyBool::new(row.py(), true)))
        }

        fn sizeof(&self, row: &Bound<'_, PyString>) -> Option<usize> {
            // SAFETY: `load` checked the calling convention.
            unsafe { Self::call(self.sizeof, row) }?.extract().ok()
        }

        /// Bytes per character of a non-ASCII string, or `None` if it also
        /// holds its UTF-8 form, which makes the size larger.
        fn width(&self, row: &Bound<'_, PyString>, len: usize) -> Option<usize> {
            let size = self.sizeof(row)?.checked_sub(self.overhead)?;
            [1, 2, 4].into_iter().find(|k| k * (len + 1) == size)
        }
    }

    #[inline]
    pub(super) fn is_ascii(row: &Bound<'_, PyString>) -> Option<bool> {
        Header::get(row.py())?.is_ascii(row)
    }

    static RECENT: [AtomicU64; 256] = [const { AtomicU64::new(0) }; 256];

    /// Record a row and return whether a recent call already had it. By then
    /// it usually has stored UTF-8, which is cheaper to reuse than another
    /// scan, so the ordinary path should take it. Only speed depends on this.
    #[inline]
    pub(super) fn seen_before(row: &Bound<'_, PyString>, len: usize) -> bool {
        const MIX: u64 = 0x9E37_79B9_7F4A_7C15;
        let hash = (row.as_ptr() as u64).wrapping_mul(MIX);
        // Temporary rows often reuse an address, so sample some characters
        // to tell a new row from the same one.
        let id = [len - 1, len / 2]
            .into_iter()
            .fold(hash ^ len as u64, |id, i| {
                (id.rotate_left(5) ^ u64::from(read(row, i))).wrapping_mul(MIX)
            });
        let slot = &RECENT[(hash >> 56) as usize];
        slot.load(Ordering::Relaxed) == id || {
            slot.store(id, Ordering::Relaxed);
            false
        }
    }

    fn has_null(row: &Bound<'_, PyString>, len: usize) -> Option<bool> {
        // SAFETY: `row` is a str and the range covers exactly its characters.
        let found =
            unsafe { ffi::PyUnicode_FindChar(row.as_ptr(), 0, 0, len as ffi::Py_ssize_t, 1) };
        if found == -2 {
            drop(PyErr::take(row.py()));
            return None;
        }
        Some(found >= 0)
    }

    pub(super) fn has_valid_text(row: &Bound<'_, PyString>, len: usize) -> Option<bool> {
        let py = row.py();
        let header = Header::get(py)?;
        if header.width(row, len)? == 1 {
            // Latin-1 has no surrogates.
            return has_null(row, len).map(|found| !found);
        }
        let mut wide = Vec::<u32>::new();
        wide.try_reserve_exact(len).ok()?;
        // SAFETY: the buffer has room for every character, and no terminator
        // is requested. All of it is initialized if the call succeeds.
        unsafe {
            let size = len as ffi::Py_ssize_t;
            if ffi::PyUnicode_AsUCS4(row.as_ptr(), wide.as_mut_ptr(), size, 0).is_null() {
                drop(PyErr::take(py));
                return None;
            }
            wide.set_len(len);
        }
        // Check in blocks without an early exit so LLVM can vectorize them.
        let invalid = |block: &[u32]| {
            block
                .iter()
                .fold(false, |bad, &c| bad | (c == 0) | (c >> 11 == 0x1B))
        };
        Some(!wide.chunks(1024).any(invalid))
    }
}

#[cfg(all(test, not(any(PyPy, GraalPy))))]
mod tests {
    use super::*;

    fn row<'py>(py: Python<'py>, code: &str) -> Bound<'py, PyString> {
        let code = std::ffi::CString::new(code).unwrap();
        py.eval(&code, None, None).unwrap().cast_into().unwrap()
    }

    #[test]
    fn finds_errors_at_block_boundaries_and_width() {
        Python::initialize();
        Python::attach(|py| {
            // Keep every row alive so that none reuses a recorded address.
            let mut rows = Vec::new();
            for fill in ["é", "Ā", "漢", "😀"] {
                let valid = row(py, &format!("'{fill}' * 2100"));
                assert!(Unencoded::new(&valid).unwrap().has_valid_text());
                for i in [0, 1, 1023, 1024, 2047, 2048, 2099] {
                    for bad in [r"\0", r"\ud800", r"\udfff"] {
                        let code = format!("'{fill}' * {i} + '{bad}' + '{fill}' * {}", 2099 - i);
                        let bad = row(py, &code);
                        assert!(!Unencoded::new(&bad).unwrap().has_valid_text(), "{code}");
                        rows.push(bad);
                    }
                }
                // Neighbours of the surrogate range are ordinary characters.
                let near = row(py, &format!(r"'{fill}' * 600 + '\ud7ff\ue000'"));
                assert!(Unencoded::new(&near).unwrap().has_valid_text());
                rows.extend([valid, near]);
            }
        });
    }

    #[test]
    fn leaves_other_rows_to_the_ordinary_path() {
        Python::initialize();
        Python::attach(|py| {
            for code in ["'a' * 4096", "'é' * 511", "'é' * 2500001"] {
                assert!(Unencoded::new(&row(py, code)).is_none(), "{code}");
            }
            // Already encoded, so borrowing it is free.
            for fill in ["é", "Ā"] {
                let encoded = row(py, &format!("'{fill}' * 600"));
                encoded.to_str().unwrap();
                assert!(!Unencoded::new(&encoded).unwrap().has_valid_text());
            }
            // The second sighting encodes the row once for later calls.
            let again = row(py, "'é' * 601");
            assert!(Unencoded::new(&again).unwrap().has_valid_text());
            assert!(Unencoded::new(&again).is_none());
        });
    }
}
