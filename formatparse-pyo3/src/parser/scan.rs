//! Shared cursor for search, eager scans and streaming scans.

use fancy_regex::{Captures, Regex};
use pyo3::prelude::*;

#[derive(Default)]
pub(super) struct ScanCursor {
    retry_overlaps: bool,
    position: usize,
    accepted_end: Option<usize>,
    candidate_end: usize,
}

impl ScanCursor {
    pub(super) fn new(fields: &super::format_parser::CompiledFields) -> Self {
        Self {
            retry_overlaps: !fields.repeated_floats.is_empty(),
            ..Self::default()
        }
    }

    /// Retry a failed repeated-number comparison one Unicode scalar past its
    /// start. Ordinary fields (especially padded text) retain their boundaries.
    pub(super) fn next<'t>(
        &mut self,
        regex: &Regex,
        text: &'t str,
    ) -> PyResult<Option<Captures<'t, str>>> {
        while self.position <= text.len() {
            let Some(captures) = regex
                .captures_from_pos(text, self.position)
                .map_err(crate::error::fancy_regex_match_error)?
            else {
                return Ok(None);
            };
            let full = captures.get(0).ok_or_else(|| {
                pyo3::exceptions::PyRuntimeError::new_err("regex match missing capture group 0")
            })?;
            self.position = if self.retry_overlaps || full.start() == full.end() {
                full.start()
                    + text[full.start()..]
                        .chars()
                        .next()
                        .map_or(1, char::len_utf8)
            } else {
                full.end()
            };
            // As in captures_iter, omit an empty match immediately following
            // a nonempty match. At end of input the cursor moves past len().
            if full.start() == full.end() && self.accepted_end == Some(full.end()) {
                continue;
            }
            self.candidate_end = full.end();
            return Ok(Some(captures));
        }
        Ok(None)
    }

    pub(super) fn accept(&mut self) {
        self.accepted_end = Some(self.candidate_end);
        self.position = self.position.max(self.candidate_end);
    }
}
