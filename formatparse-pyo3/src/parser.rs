//! Parser module for formatparse
//!
//! This module contains the core parsing logic, organized into sub-modules:
//! - `pattern`: Parses format strings into field specifications
//! - `regex`: Builds regex patterns from field specifications
//! - `matching`: Executes regex matches and extracts values
//! - `format_parser`: Main FormatParser struct and Format class

pub(crate) mod batch;
pub mod optional;
pub mod pattern;
// regex module is in formatparse-core
mod field_filter;
pub mod findall_engine;
pub mod findall_iter;
pub mod format_parser;
pub mod format_parser_pymethods;
mod input;
mod match_only;
pub mod matching;
mod multi;
pub mod raw_match;
pub(crate) mod scan;
mod unencoded;

pub use findall_iter::FindallIter;
pub use format_parser::FormatParser;
pub use format_parser_pymethods::Format;
pub use multi::MultiFormatParser;
pub use pattern::parse_field_path;
