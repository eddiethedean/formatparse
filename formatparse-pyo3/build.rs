fn main() {
    // Expose the interpreter cfgs (PyPy, GraalPy) used by parser/unencoded.rs.
    pyo3_build_config::use_pyo3_cfgs();
}
