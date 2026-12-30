//! Reject impossible values before the full matcher allocates captures.
use fancy_regex::Expr;
use regex_syntax::hir::{Class, ClassUnicode, ClassUnicodeRange, HirKind};

/// One repeated character class with optional fixed ASCII literals. This filter
/// never accepts a match, so the regex still determines captures and spans.
pub(super) struct FieldFilter {
    prefix: usize,
    suffix: usize,
    minimum: usize,
    maximum: usize,
    ascii: [bool; 256],
    unicode: Box<[ClassUnicodeRange]>,
}

const SAMPLE: usize = 32;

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
        // High bytes stay false so the fast scan can index by any byte.
        let mut ascii = [false; 256];
        for range in class.ranges() {
            if !range.start().is_ascii() {
                break;
            }
            ascii[range.start() as usize..=(range.end() as usize).min(127)].fill(true);
        }
        let ranges = class.ranges();
        let first = ranges.partition_point(|r| r.end().is_ascii());
        Some(Self {
            prefix,
            suffix,
            minimum: *lo,
            maximum: *hi,
            ascii,
            unicode: ranges[first..].into(),
        })
    }

    // The ASCII scan stopped at a character boundary. Unicode classes can
    // contain disjoint ranges whose characters share the same UTF-8 lead byte.
    fn rejects_unicode(&self, rest: &str, offset: usize) -> bool {
        // Short bounds are cheap to check. For a larger bound, first rule
        // out invalid characters before counting the rest of the field.
        if self.maximum < SAMPLE && self.too_long(rest, offset) {
            return true;
        }
        // A Unicode range search costs more than an ASCII lookup. Inspect
        // the first non-ASCII character and its neighbour, then let the regex
        // confirm possible matches without repeating a long run of searches.
        for c in rest.chars().take(2) {
            let allowed = if c.is_ascii() {
                self.ascii[c as usize]
            } else {
                let i = self.unicode.partition_point(|r| r.end() < c);
                self.unicode.get(i).is_some_and(|r| r.start() <= c)
            };
            if !allowed {
                return true;
            }
        }
        self.maximum >= SAMPLE && self.too_long(rest, offset)
    }

    fn too_long(&self, rest: &str, checked: usize) -> bool {
        let Some(remaining) = self.maximum.checked_sub(checked) else {
            return true;
        };
        rest.len() > remaining && rest.chars().nth(remaining).is_some()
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
        let value = &bytes[self.prefix..end];
        if width > self.maximum && self.unicode.is_empty() {
            return true;
        }
        // Check late failures and the interior before attempting a length
        // scan. A rejected ASCII byte needs no character decoding.
        if let Some(&last) = value.last() {
            if !self.ascii[last as usize] && (last.is_ascii() || self.unicode.is_empty()) {
                return true;
            }
        }
        let sample = &value[..width.min(SAMPLE)];
        if let Some(i) = sample.iter().position(|&b| !self.ascii[b as usize]) {
            return value[i].is_ascii()
                || self.unicode.is_empty()
                || self.rejects_unicode(&input[self.prefix + i..end], i);
        }
        width > self.maximum && self.too_long(&input[self.prefix + sample.len()..end], sample.len())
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
        // ł shares a leading byte with ſ and € shares one with K.
        assert!(letters.rejects("code=ł"));
        assert!(letters.rejects("code=K€"));
        assert!(letters.rejects("code=aſł"));
    }

    #[test]
    fn counts_only_characters_beyond_the_sample() {
        let filter = FieldFilter::compile(r"code=(\d{1,33}):end").unwrap();
        for prefix in ["1".repeat(32), "١".repeat(32), "1١".repeat(16)] {
            assert!(!filter.rejects(&format!("code={prefix}４:end")));
            assert!(filter.rejects(&format!("code={prefix}４5:end")));
        }
        let short = FieldFilter::compile(r"code=(\d{1,2})").unwrap();
        assert!(short.rejects("code=123４"));
        assert!(!short.rejects("code=1２"));
    }

    #[test]
    fn standalone_checks_both_ends_and_allows_empty_repetitions() {
        let filter = FieldFilter::compile("([0-9a-f]*)").unwrap();
        let hex = "a".repeat(32);
        assert!(!filter.rejects(""));
        assert!(!filter.rejects(&hex));
        assert!(filter.rejects(&format!("{hex}!")));
        assert!(filter.rejects(&format!("!{hex}")));
        for i in 0..hex.len() {
            assert!(filter.rejects(&format!("{}!{}", &hex[..i], &hex[i..])));
        }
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
