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
    allowed: [bool; 256],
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
        // UTF-8 leading bytes increase monotonically with the code point.
        // For isolated case folds (e.g. ſ and K), keep only their actual
        // continuation bytes. Wider ranges admit all continuation bytes.
        let lead = |c: char| c.encode_utf8(&mut [0; 4]).as_bytes()[0] as usize;
        let mut allowed = [false; 256];
        for range in class.ranges() {
            if range.start() == range.end() {
                for &b in range.start().encode_utf8(&mut [0; 4]).as_bytes() {
                    allowed[b as usize] = true;
                }
            } else {
                allowed[lead(range.start())..=lead(range.end())].fill(true);
                if !range.end().is_ascii() {
                    allowed[0x80..0xc0].fill(true);
                }
            }
        }
        let ranges = class.ranges();
        let first = ranges.partition_point(|r| r.end().is_ascii());
        Some(Self {
            prefix,
            suffix,
            minimum: *lo,
            maximum: *hi,
            allowed,
            unicode: ranges[first..].into(),
        })
    }

    // A byte may belong to a different valid character. Check the sample
    // while counting characters. Reuse the last range so a run of Arabic
    // digits, for example, needs only one binary search.
    fn rejects_unicode(&self, field: &str) -> bool {
        let mut previous: Option<&ClassUnicodeRange> = None;
        let mut chars = field.chars();
        for (index, c) in chars.by_ref().take(SAMPLE).enumerate() {
            if index == self.maximum {
                return true;
            }
            if c.is_ascii() {
                if !self.allowed[c as usize] {
                    return true;
                }
            } else if !previous.is_some_and(|r| r.start() <= c && c <= r.end()) {
                let i = self.unicode.partition_point(|r| r.end() < c);
                previous = self.unicode.get(i);
                if !previous.is_some_and(|r| r.start() <= c) {
                    return true;
                }
            }
        }
        // The sample covers all short bounds. For longer fields continue
        // from the current character boundary without rescanning the prefix.
        self.maximum >= SAMPLE
            && field.len() > self.maximum
            && chars.nth(self.maximum - SAMPLE).is_some()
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
        let field = &input[self.prefix..end];
        let value = field.as_bytes();
        // An ASCII prefix one byte past the bound proves the field is
        // overlong. Check the first byte before scanning a large prefix.
        if width > self.maximum
            && (self.unicode.is_empty()
                || !self.allowed[value[0] as usize]
                || value[..=self.maximum].is_ascii())
        {
            return true;
        }
        let sample = &value[..width.min(SAMPLE)];
        if value.last().is_some_and(|&b| !self.allowed[b as usize]) {
            return true;
        }
        // On short fields the byte and length checks cost less than range
        // lookups. On longer Unicode fields inspect characters first.
        let ascii = sample.is_ascii();
        if (ascii || width <= 16)
            && (sample.iter().any(|&b| !self.allowed[b as usize])
                || (width > self.maximum && field.chars().nth(self.maximum).is_some()))
        {
            return true;
        }
        !ascii && self.rejects_unicode(field)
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
    fn rejects_invalid_characters_after_unicode_prefixes() {
        let letters = FieldFilter::compile("code=([a-z]+):end").unwrap();
        assert!(!letters.rejects("code=ſſK:end"));
        assert!(!letters.rejects("code=KKſ:end"));
        for value in ["KKé", "ſſ!a", "ſſł", "KK€", "KKKKKé"] {
            assert!(letters.rejects(&format!("code={value}:end")));
        }
        // Ū and ℿ combine bytes that occur in ſ and K. The exact range
        // check must distinguish them even in the middle of the field.
        assert!(letters.rejects("code=ſſŪa:end"));
        assert!(letters.rejects("code=KKℿa:end"));
        for count in [4, 8, 16, 31] {
            let prefix = "ſ".repeat(count);
            assert!(letters.rejects(&format!("code={prefix}Ū:end")));
            assert!(letters.rejects(&format!("code={prefix}ℿa:end")));
            assert!(!letters.rejects(&format!("code={prefix}K:end")));
        }
        let digits = FieldFilter::compile(r"code=(\d{1,4}):end").unwrap();
        assert!(digits.rejects("code=١١é:end"));
        assert!(!digits.rejects("code=١١２3:end"));
    }

    #[test]
    fn checks_unicode_membership_and_bounds_in_the_same_scan() {
        for limit in [16, 17, 31, 32, 33, 64, 256] {
            let filter = FieldFilter::compile(&format!("code=([a-z]{{1,{limit}}}):end")).unwrap();
            let value = "K".repeat(limit);
            assert!(!filter.rejects(&format!("code={value}:end")));
            assert!(filter.rejects(&format!("code={value}ſ:end")));
            let tail = "K".repeat(limit - 2);
            for prefix in ["a!", "K!", "ŪK", "ła"] {
                assert!(filter.rejects(&format!("code={prefix}{tail}:end")));
            }
        }
    }

    #[test]
    fn checks_ascii_bounds_and_counts_multibyte_characters() {
        let letters = FieldFilter::compile("([a-z]{1,64})").unwrap();
        assert!(!letters.rejects(&"a".repeat(64)));
        assert!(letters.rejects(&"a".repeat(65)));
        assert!(!letters.rejects(&format!("{}K", "a".repeat(63))));
        assert!(letters.rejects(&format!("{}K", "a".repeat(64))));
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
