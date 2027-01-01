Installation
============

From PyPI
---------

The easiest way to install formatparse is using pip:

.. code-block:: bash

   pip install formatparse

From Source
-----------

To install a checkout into an active Python virtual environment, install
`rustup <https://rustup.rs/>`_ and run the following commands. Pip installs
Maturin in an isolated build environment.

.. code-block:: bash

   git clone https://github.com/eddiethedean/formatparse.git
   cd formatparse
   python -m pip install .

For an editable development environment, see :doc:`contributing` for
setup, rebuilding the native extension and running tests.

Requirements
------------

- Python 3.11+
- Rust 1.83+ for source builds. In a Git checkout, rustup selects the
  development toolchain from ``rust-toolchain.toml``.
- maturin (for building from source)

