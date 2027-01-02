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
    maximum_bytes: usize,
    allowed: [bool; 256],
    unicode: Box<[ClassUnicodeRange]>,
    bitmap: Box<[u64]>,
}

const SAMPLE: usize = 32;
const START: usize = 2;
const TAIL: usize = 6;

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
        let unicode = &ranges[first..];
        let bitmap = class_bits(unicode);
        // Keep ranges crossing the bitmap boundary for their uncovered tail.
        let covered = bitmap.len() * 64;
        let remaining = unicode.partition_point(|r| (r.end() as usize) < covered);
        Some(Self {
            bitmap,
            prefix,
            suffix,
            minimum: *lo,
            maximum: *hi,
            // Ranges are sorted and include case folds. The last code point
            // therefore gives the widest possible UTF-8 encoding.
            maximum_bytes: hi.saturating_mul(ranges.last()?.end().len_utf8()),
            allowed,
            unicode: unicode[remaining..].into(),
        })
    }

    #[inline]
    pub(super) fn allows_byte(&self, byte: u8) -> bool {
        self.allowed[byte as usize]
    }

    // A suffix fold can shorten the apparent field. Only a required
    // class is guaranteed to own the first byte at a known field start.
    #[inline]
    pub(super) fn rejects_start(&self, candidate: &[u8]) -> bool {
        candidate.len() < self.minimum || (self.minimum != 0 && !self.allows_byte(candidate[0]))
    }

    /// Check the first field character for callers without UTF-8. It sits at a
    /// fixed position since each literal character consumes exactly one.
    pub(super) fn rejects_char_at(&self, char_at: impl FnOnce(usize) -> Option<char>) -> bool {
        self.minimum != 0 && char_at(self.prefix).is_some_and(|c| !self.allows(c, &mut None))
    }

    #[inline]
    fn allows<'a>(&'a self, c: char, last: &mut Option<&'a ClassUnicodeRange>) -> bool {
        if c.is_ascii() {
            return self.allows_byte(c as u8);
        }
        let point = c as usize;
        if let Some(word) = self.bitmap.get(point / 64) {
            return word & (1u64 << (point % 64)) != 0;
        }
        // Characters outside the bitmap often occur in runs from one
        // script. Reuse its range across both ends of this field.
        if last.is_some_and(|r| r.start() <= c && c <= r.end()) {
            return true;
        }
        let i = self.unicode.partition_point(|r| r.end() < c);
        *last = self.unicode.get(i);
        last.is_some_and(|r| r.start() <= c)
    }

    // Check the ends independently of the length of the valid prefix.
    // Bound expensive range lookups even when consecutive characters
    // belong to different scripts.
    fn rejects_unicode(&self, field: &str) -> bool {
        let mut chars = field.chars();
        let mut last = None;
        let mut invalid = |c| !self.allows(c, &mut last);
        // Reject invalid starts before counting a long bounded field.
        if chars.by_ref().take(START).any(&mut invalid) {
            return true;
        }
        if field.len() > self.maximum && field.chars().count() > self.maximum {
            return true;
        }
        if chars.by_ref().rev().take(TAIL).any(&mut invalid) {
            return true;
        }
        chars.take(SAMPLE - START).any(invalid)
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
        // A multibyte literal fold (e.g. K matching k) can shift the
        // boundaries and make the field appear wider. Leave these rows
        // to the regex before applying any upper bound.
        let end = bytes.len() - self.suffix;
        if !bytes[..self.prefix].is_ascii() {
            return false;
        }
        if !bytes[end..].is_ascii() {
            return self.rejects_start(&bytes[self.prefix..end]);
        }
        if width > self.maximum_bytes {
            return true;
        }
        let field = &input[self.prefix..end];
        let value = field.as_bytes();
        if width > self.maximum
            && (!self.allowed[value[0] as usize] || value[..=self.maximum].is_ascii())
        {
            return true;
        }
        let head = &value[..width.min(SAMPLE)];
        // The last bytes also reveal whether any of the last few
        // characters is non-ASCII, even after a long ASCII prefix.
        let tail = &value[width.saturating_sub(TAIL)..];
        if tail.iter().rev().any(|&b| !self.allowed[b as usize]) {
            return true;
        }
        if head.is_ascii() && tail.is_ascii() {
            return head.iter().any(|&b| !self.allowed[b as usize])
                || (width > self.maximum && field.chars().nth(self.maximum).is_some());
        }
        self.rejects_unicode(field)
    }
}

// Cover the Basic Multilingual Plane and Supplementary Multilingual Plane
// with at most 16 KiB, independent of how fragmented the class is. Small
// classes and higher planes use sorted ranges.
fn class_bits(ranges: &[ClassUnicodeRange]) -> Box<[u64]> {
    if ranges.len() < 64 {
        return Box::default();
    }
    let mut bits = Vec::new();
    for r in ranges {
        let start = r.start() as usize;
        let end = (r.end() as usize).min(0x1_FFFF);
        if start > end {
            break;
        }
        // Ranges are sorted. Grow through the last word of this range,
        // merging any ranges that share a word.
        bits.resize(end / 64 + 1, 0u64);
        for (index, word) in bits.iter_mut().enumerate().skip(start / 64) {
            let offset = index * 64;
            let lo = start.saturating_sub(offset);
            let hi = (end - offset).min(63);
            *word |= (u64::MAX << lo) & (u64::MAX >> (63 - hi));
        }
    }
    bits.into_boxed_slice()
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
    use super::{character_class, FieldFilter};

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
    fn folded_suffix_leaves_a_required_field_start_in_place() {
        let required = FieldFilter::compile(r"k(\w+)s").unwrap();
        assert!(required.rejects("k!ſ"));
        assert!(!required.rejects("kαſ"));
        assert!(!required.rejects("Kαſ"));
        let optional = FieldFilter::compile("k([0-9]*)s").unwrap();
        assert!(!optional.rejects("kſ"));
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
    fn checks_unicode_membership_and_bounds() {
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
    fn rejects_late_misses_across_scripts_and_folded_literals() {
        let words = FieldFilter::compile(r"code=(\w+):end").unwrap();
        let digits = FieldFilter::compile(r"(\d{1,32})").unwrap();
        let letters = FieldFilter::compile("([a-z]+)").unwrap();
        for n in [4, 6, 16, 32, 128] {
            let prefix = "α雪".repeat(n);
            assert!(!words.rejects(&format!("code={prefix}:end")));
            for tail in ["!a", "×α雪α雪", "🦦"] {
                assert!(words.rejects(&format!("code={prefix}{tail}:end")));
            }
            assert!(letters.rejects(&format!("{}Ūb", "a".repeat(n))));
        }
        assert!(!digits.rejects(&"٢३".repeat(16)));
        assert!(digits.rejects(&format!("{}२", "٢३".repeat(16))));
        let folded = FieldFilter::compile("k([0-9]{1,2})s").unwrap();
        assert!(!folded.rejects("K12ſ"));
    }

    #[test]
    fn unicode_membership_agrees_with_ranges_across_all_planes() {
        for pattern in [r"\w", r"\d", r"\W", r"[\p{L}\p{N}]"] {
            let filter = FieldFilter::compile(&format!("({pattern}+)")).unwrap();
            assert!(filter.bitmap.len() * 64 > 0x10000);
            let mut last = None;
            let mut class = character_class(pattern, false).unwrap();
            class.union(&character_class(pattern, true).unwrap());
            let mut ranges = class.ranges().iter().peekable();
            for c in '\0'..=char::MAX {
                while ranges.peek().is_some_and(|r| r.end() < c) {
                    ranges.next();
                }
                let expected = ranges.peek().is_some_and(|r| r.start() <= c);
                assert_eq!(filter.allows(c, &mut last), expected, "{pattern} {c:?}");
            }
        }
    }

    #[test]
    fn fragmented_classes_keep_bitmap_lookups_and_ranges_crossing_the_boundary() {
        let extra: String = (0..512)
            .map(|i| char::from_u32(0x20100 + i * 256).unwrap())
            .collect();
        let filter =
            FieldFilter::compile(&format!(r"([α雪𐐀\x{{1FFFE}}-\x{{20001}}{extra}]+)")).unwrap();
        assert_eq!(filter.bitmap.len() * 64, 0x20000);
        assert_eq!(filter.unicode[0].start(), '\u{1fffe}');
        assert!(!filter.rejects("α雪𐐀\u{1ffff}\u{20000}\u{20001}"));
        assert!(filter.rejects("α雪𐐀\u{1fffd}"));
        assert!(filter.rejects("α雪𐐀\u{20002}"));
        for c in extra.chars() {
            assert!(!filter.rejects(&c.to_string()));
            let next = char::from_u32(c as u32 + 1).unwrap();
            assert!(filter.rejects(&next.to_string()));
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
