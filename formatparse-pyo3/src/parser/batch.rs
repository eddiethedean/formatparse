//! One compiled pattern per batch. Workers only capture against borrowed rows.
//! Conversion, optional retries and exceptions stay on the calling thread.
use super::format_parser::Converters;
use super::format_parser_pymethods::validate_input;
use super::matching::LayoutMatch;
use super::FormatParser;
use crate::error::is_recoverable;
use crate::match_rs::Evaluation;
use crate::pattern_cache::get_or_create_normalized_parser;
use crate::pattern_normalize::prepare_compiled_pattern;
use pyo3::exceptions::{PyBaseException, PyRuntimeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyIterator, PyList};
use rayon::prelude::*;
use rayon::{ThreadPool, ThreadPoolBuilder};
use std::sync::Arc;

const CHUNK_SIZE: usize = 64;

#[pyclass(name = "_BatchParser", module = "_formatparse")]
pub(crate) struct BatchParser {
    // None represents a malformed pattern that parse() treats as a mismatch.
    parser: Option<Arc<FormatParser>>,
    pool: Option<ThreadPool>,
    case_sensitive: bool,
    evaluate_result: bool,
    collect_errors: bool,
}

/// Indexed collection preserves order even when a later row finishes first.
/// Never short-circuit on a worker error: an earlier conversion can still fail.
fn ordered_map<'a, T: Send>(
    pool: &ThreadPool,
    rows: &'a [String],
    capture: impl Fn(&'a String) -> T + Sync + Send,
) -> Vec<T> {
    pool.install(|| rows.par_iter().map(capture).collect())
}

#[pymethods]
impl BatchParser {
    #[new]
    #[pyo3(signature = (pattern, extra_types, case_sensitive, evaluate_result, collect_errors, workers))]
    fn new(
        py: Python<'_>,
        pattern: &str,
        extra_types: Option<Converters>,
        case_sensitive: bool,
        evaluate_result: bool,
        collect_errors: bool,
        workers: usize,
    ) -> PyResult<Self> {
        Self::compile(
            py,
            pattern,
            extra_types.as_ref(),
            case_sensitive,
            evaluate_result,
            collect_errors,
            workers,
        )
    }

    /// Read and finish at most one chunk. Return the successful prefix even
    /// when pulling or parsing the next row failed. Do not poll a spent source.
    fn read_chunk(
        &self,
        py: Python<'_>,
        mut source: Bound<'_, PyIterator>,
        start: usize,
        extra_types: Option<Converters>,
    ) -> PyResult<(Py<PyAny>, Option<Py<PyBaseException>>, bool)> {
        let limit = if self.pool.is_some() { CHUNK_SIZE } else { 1 };
        let mut rows = Vec::with_capacity(limit);
        let mut input_error = None;
        while rows.len() < limit {
            let Some(item) = source.next() else { break };
            match item.and_then(|obj| obj.extract::<String>()).and_then(|s| {
                validate_input(&s)?;
                Ok(s)
            }) {
                Ok(row) => rows.push(row),
                // Never run buffered callbacks after the source was interrupted.
                Err(err) if !is_recoverable(py, &err) => return Err(err),
                Err(err) => {
                    input_error = Some(err);
                    break;
                }
            }
        }
        let evaluation = Evaluation::new(self.evaluate_result, extra_types.as_ref())?;
        let mut out = Vec::with_capacity(rows.len());
        let failure = match self.append(
            py,
            &rows,
            start,
            extra_types.as_ref(),
            &evaluation,
            &mut out,
        ) {
            Ok(()) => input_error,
            Err(err) if is_recoverable(py, &err) => Some(err),
            Err(err) => return Err(err),
        };
        let results = if self.evaluate_result && extra_types.as_ref().is_some_and(|m| !m.is_empty())
        {
            // A converter can return the owner of this stream. Keep the values
            // of pending results in Python containers (including on PyPy).
            // The first row is popped before yielding, so it needs no parking.
            let pending = PyList::empty(py);
            for (index, item) in out.into_iter().enumerate().rev() {
                if index != 0 {
                    if let Ok(result) = item.bind(py).cast::<crate::ParseResult>() {
                        let window = PyDict::new(py);
                        result.borrow_mut().park_values(&window)?;
                        window.set_item("result", item)?;
                        pending.append(window)?;
                        continue;
                    }
                }
                pending.append(item)?;
            }
            pending.into()
        } else {
            evaluation.result_list(py, out)?
        };
        Ok((
            results,
            failure.map(|err| err.into_value(py)),
            rows.len() < limit,
        ))
    }

    #[staticmethod]
    fn restore(item: Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
        let Ok(window) = item.cast::<PyDict>() else {
            return Ok(item.unbind());
        };
        let result = window.call_method1("pop", ("result",))?;
        result
            .cast::<crate::ParseResult>()?
            .borrow_mut()
            .restore_values(window)?;
        Ok(result.unbind())
    }

    fn close(&mut self) {
        self.pool = None;
    }
}

impl BatchParser {
    fn compile(
        py: Python<'_>,
        pattern: &str,
        extra_types: Option<&Converters>,
        case_sensitive: bool,
        evaluate_result: bool,
        collect_errors: bool,
        workers: usize,
    ) -> PyResult<Self> {
        if collect_errors && !evaluate_result {
            return Err(PyValueError::new_err(
                "collect_errors requires evaluate_result=True",
            ));
        }
        if workers == 0 {
            return Err(PyValueError::new_err("workers must be positive"));
        }
        let compiled = prepare_compiled_pattern(pattern)
            .and_then(|normalized| get_or_create_normalized_parser(&normalized, extra_types));
        let parser = match compiled {
            Ok(p) => Some(p),
            Err(err)
                if !collect_errors && err.is_instance_of::<crate::PatternParseMismatch>(py) =>
            {
                None
            }
            Err(err) => return Err(err),
        };
        let pool = if workers > 1 && parser.is_some() {
            Some(
                ThreadPoolBuilder::new()
                    .num_threads(workers.min(CHUNK_SIZE))
                    .build()
                    .map_err(|err| PyRuntimeError::new_err(err.to_string()))?,
            )
        } else {
            None
        };
        Ok(Self {
            parser,
            pool,
            case_sensitive,
            evaluate_result,
            collect_errors,
        })
    }

    fn append<'a>(
        &self,
        py: Python<'_>,
        rows: &'a [String],
        start: usize,
        extra_types: Option<&Converters>,
        evaluation: &Evaluation,
        out: &mut Vec<Py<PyAny>>,
    ) -> PyResult<()> {
        let Some(parser) = &self.parser else {
            out.extend(rows.iter().map(|_| py.None()));
            return Ok(());
        };
        let case_sensitive = self.case_sensitive;
        let capture = |s: &'a String| parser.capture_layout(s, case_sensitive);
        let mut finish = |s: &str, matched: PyResult<Option<LayoutMatch<'a>>>| {
            let result = matched
                .and_then(|m| parser.finish_parse(s, m, case_sensitive, extra_types, evaluation));
            let obj = match result {
                Ok(Some(obj)) => {
                    crate::result::normalize_python_result_spans(obj.bind(py), s)?;
                    obj
                }
                Ok(None) => py.None(),
                Err(err) if self.collect_errors => {
                    evaluation.batch_error(py, start + out.len(), s, err)?
                }
                Err(err) => return Err(evaluation.annotate(err, s, Some(0))),
            };
            out.push(obj);
            Ok(())
        };
        if let Some(pool) = &self.pool {
            for chunk in rows.chunks(CHUNK_SIZE) {
                let matches = py.detach(|| ordered_map(pool, chunk, capture));
                for (row, matched) in chunk.iter().zip(matches) {
                    finish(row, matched)?;
                }
            }
        } else {
            for row in rows {
                finish(row, capture(row))?;
            }
        }
        Ok(())
    }
}

/// Eager calls snapshot and validate the entire input before compilation.
#[pyfunction]
#[pyo3(signature = (pattern, strings, extra_types=None, case_sensitive=false, evaluate_result=true, *, collect_errors=false, workers=1))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn parse_batch(
    py: Python<'_>,
    pattern: &str,
    strings: Vec<String>,
    extra_types: Option<Converters>,
    case_sensitive: bool,
    evaluate_result: bool,
    collect_errors: bool,
    workers: usize,
) -> PyResult<Py<PyAny>> {
    if collect_errors && !evaluate_result {
        return Err(PyValueError::new_err(
            "collect_errors requires evaluate_result=True",
        ));
    }
    for row in &strings {
        validate_input(row)?;
    }
    let batch = BatchParser::compile(
        py,
        pattern,
        extra_types.as_ref(),
        case_sensitive,
        evaluate_result,
        collect_errors,
        workers,
    )?;
    let evaluation = Evaluation::new(evaluate_result, extra_types.as_ref())?;
    let mut out = Vec::with_capacity(strings.len());
    batch.append(py, &strings, 0, extra_types.as_ref(), &evaluation, &mut out)?;
    evaluation.result_list(py, out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{mpsc, Mutex};
    use std::time::Duration;

    #[test]
    fn later_worker_can_finish_first_without_reordering_results() {
        let pool = ThreadPoolBuilder::new().num_threads(2).build().unwrap();
        let rows = ["slow".to_owned(), "fast".to_owned()];
        let (send, recv) = mpsc::channel();
        let recv = Mutex::new(recv);
        let results = ordered_map(&pool, &rows, |row| {
            if row == "slow" {
                // A timeout fails the test instead of hanging on a sequential map.
                recv.lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap();
            } else {
                send.send(()).unwrap();
            }
            row.as_str()
        });
        assert_eq!(results, ["slow", "fast"]);
    }
}
