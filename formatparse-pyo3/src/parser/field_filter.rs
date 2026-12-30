//! Reject impossible values before the full matcher allocates captures.
use fancy_regex::Expr;
use regex_syntax::hir::{Class, ClassUnicode, HirKind};

/// One repeated character class with optional fixed ASCII literals. This filter
/// never accepts a match, so the regex still determines captures and spans.
pub(super) struct FieldFilter {
    prefix: usize,
    suffix: usize,
    minimum: usize,
    maximum: usize,
    ascii_only: bool,
    allowed: [u64; 4],
}

impl FieldFilter {
    pub(super) fn compile(regex: &str) -> Option<Self> {
        // Inspect the emitted regex rather than inferring field boundaries
        // from the format. Whitespace, padding and assertions can change them.
        let tree = Expr::parse_tree(regex).ok()?;
        let parts = match &tree.expr {
            Expr::Concat(parts) => parts.as_slice(),
            expr => std::slice::from_ref(expr),
        };
        let (index, group) = parts.iter().enumerate().find_map(|(i, part)| match part {
            Expr::Group(group) => Some((i, group.as_ref())),
            _ => None,
        })?;
        let Expr::Repeat { child, lo, hi, .. } = group else {
            return None;
        };
        let Expr::Delegate { inner, .. } = child.as_ref() else {
            return None;
        };
        let prefix = literal_width(&parts[..index])?;
        let suffix = literal_width(&parts[index + 1..])?;
        // Folding can add characters (including K and ſ) or remove them
        // from negated classes. Keep every possible match in either mode.
        let mut class = character_class(inner, false)?;
        class.union(&character_class(inner, true)?);
        let mut allowed = [0; 4];
        // UTF-8 leading bytes are monotonic in code point order. Characters
        // sharing a leading byte still need the regex to distinguish them.
        let lead = |c: char| c.encode_utf8(&mut [0; 4]).as_bytes()[0];
        for range in class.ranges() {
            for b in lead(range.start())..=lead(range.end()) {
                allowed[usize::from(b >> 6)] |= 1 << (b & 63);
            }
        }
        if !class.is_ascii() {
            // Any continuation byte may follow a permitted leading byte.
            allowed[2] = u64::MAX;
        }
        Some(Self {
            prefix,
            suffix,
            minimum: *lo,
            maximum: *hi,
            ascii_only: class.is_ascii(),
            allowed,
        })
    }

    #[inline]
    fn excludes(&self, byte: u8) -> bool {
        self.allowed[usize::from(byte >> 6)] & (1 << (byte & 63)) == 0
    }

    #[inline]
    pub(super) fn rejects(&self, input: &str) -> bool {
        let bytes = input.as_bytes();
        let Some(width) = bytes.len().checked_sub(self.prefix + self.suffix) else {
            return true;
        };
        if width < self.minimum {
            return true;
        }
        // A multibyte fold (e.g. K matching k) can shift either boundary.
        // Leave those rows to the full matcher. Bound the extra work on hits.
        let end = bytes.len() - self.suffix;
        if !bytes[..self.prefix].is_ascii() || !bytes[end..].is_ascii() {
            return false;
        }
        let value = &input[self.prefix..end];
        // ASCII boundaries ensure this slice contains complete characters.
        // For Unicode, stop counting as soon as the upper bound is exceeded.
        if width > self.maximum && (self.ascii_only || value.chars().nth(self.maximum).is_some()) {
            return true;
        }
        let bytes = value.as_bytes();
        // The standalone boolean matcher is cheap. Check the last byte for
        // late misses and only a short prefix to limit duplicate work on hits.
        if self.prefix == 0 && self.suffix == 0 {
            return bytes.last().is_some_and(|&b| self.excludes(b))
                || bytes.iter().take(4).any(|&b| self.excludes(b));
        }
        bytes.iter().take(32).any(|&b| self.excludes(b))
    }
}

fn literal_width(parts: &[Expr]) -> Option<usize> {
    parts
        .iter()
        .map(|part| match part {
            Expr::Literal { val, .. } if val.is_ascii() => Some(val.len()),
            _ => None,
        })
        .sum()
}

fn character_class(pattern: &str, fold: bool) -> Option<ClassUnicode> {
    let hir = regex_syntax::ParserBuilder::new()
        .case_insensitive(fold)
        .build()
        .parse(pattern)
        .ok()?;
    match hir.into_kind() {
        HirKind::Class(Class::Unicode(class)) => Some(class),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::FieldFilter;

    #[test]
    fn checks_only_the_field_and_leaves_possible_matches_to_the_regex() {
        let filter = FieldFilter::compile("code=(?P<n>[0-9a-f]{2,}):end").unwrap();
        assert!(filter.rejects("code=bad-42:end"));
        assert!(filter.rejects("code=a:end"));
        assert!(!filter.rejects("code=Af:end"));
        assert!(filter.rejects("code=éé:end"));
        let empty = FieldFilter::compile("code=([0-9]*)").unwrap();
        assert!(!empty.rejects("code="));
        assert!(empty.rejects("code=1x"));
    }

    #[test]
    fn checks_bounds_without_counting_multibyte_characters_as_bytes() {
        let hex = FieldFilter::compile("code=([0-9a-f]{2,4}):end").unwrap();
        assert!(!hex.rejects("code=ff:end"));
        assert!(!hex.rejects("code=ABCD:end"));
        assert!(hex.rejects("code=abcde:end"));
        assert!(hex.rejects("code=ffé:end"));
        let letters = FieldFilter::compile("K([a-z]{1,2})S").unwrap();
        assert!(!letters.rejects("KKſS"));
        assert!(!letters.rejects("Kabſ"));
        assert!(letters.rejects("KabcS"));
        let digits = FieldFilter::compile(r"code=(\d{2})").unwrap();
        assert!(!digits.rejects("code=١٢"));
        let bare = FieldFilter::compile("([0-9a-f]+)").unwrap();
        assert!(bare.rejects("ＦＦ"));
        assert!(!bare.rejects("ff"));
    }

    #[test]
    fn rejects_overlong_unicode_and_impossible_utf8_leading_bytes() {
        let digits = FieldFilter::compile(r"code=(\d{2,4}):end").unwrap();
        for value in ["١٢٣٤٥", "１２３４５", "1٢3٤5"] {
            assert!(digits.rejects(&format!("code={value}:end")));
        }
        for value in ["١٢", "１２３４", "1٢3٤"] {
            assert!(!digits.rejects(&format!("code={value}:end")));
        }
        let letters = FieldFilter::compile("code=([a-z]+)").unwrap();
        assert!(letters.rejects("code=é"));
        assert!(!letters.rejects("code=Kſ"));
        // The same UTF-8 leading byte as ſ. The regex decides this case.
        assert!(!letters.rejects("code=ł"));
    }

    #[test]
    fn standalone_checks_both_ends_and_allows_empty_repetitions() {
        let filter = FieldFilter::compile("([0-9a-f]*)").unwrap();
        let hex = "a".repeat(32);
        assert!(!filter.rejects(""));
        assert!(!filter.rejects(&hex));
        assert!(filter.rejects(&format!("{hex}!")));
        assert!(filter.rejects(&format!("!{hex}")));
    }

    #[test]
    fn skips_variable_boundaries_and_compound_patterns() {
        for regex in [
            r"code=\s+([a-f]+)",
            "code=([a-f]+|xyz)",
            "([a-f]+):([0-9]+)",
            "code=([a-z]+)(?=x)",
        ] {
            assert!(FieldFilter::compile(regex).is_none(), "{regex}");
        }
    }
}
