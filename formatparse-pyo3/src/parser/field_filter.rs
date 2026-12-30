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
    unicode: UnicodeSet,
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
        Some(Self {
            prefix,
            suffix,
            minimum: *lo,
            maximum: *hi,
            // Ranges are sorted and include case folds. The last code point
            // therefore gives the widest possible UTF-8 encoding.
            maximum_bytes: hi.saturating_mul(ranges.last()?.end().len_utf8()),
            allowed,
            unicode: UnicodeSet::new(ranges),
        })
    }

    fn rejects_unicode(&self, field: &str) -> bool {
        match &self.unicode {
            UnicodeSet::Bitmap(bitmap) => self.rejects_sample(field, |c| !bitmap.contains(c)),
            UnicodeSet::Ranges(ranges) => {
                let mut last: Option<&ClassUnicodeRange> = None;
                self.rejects_sample(field, |c| {
                    if c.is_ascii() {
                        return !self.allowed[c as usize];
                    }
                    // Reuse a range across both ends of the field.
                    if last.is_some_and(|r| r.start() <= c && c <= r.end()) {
                        return false;
                    }
                    let i = ranges.partition_point(|r| r.end() < c);
                    last = ranges.get(i);
                    last.is_none_or(|r| r.start() > c)
                })
            }
        }
    }

    // Check both ends independently of the length of the valid prefix.
    fn rejects_sample(&self, field: &str, mut invalid: impl FnMut(char) -> bool) -> bool {
        let mut chars = field.chars();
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
        if !bytes[..self.prefix].is_ascii() || !bytes[end..].is_ascii() {
            return false;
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

// Large classes such as \w span many scripts. Index all Unicode planes
// in 256-code-point pages, sharing empty pages and fully covered pages.
// One-byte indices bound the index to 4352 bytes and page data to 8 KiB.
enum UnicodeSet {
    Ranges(Box<[ClassUnicodeRange]>),
    Bitmap(Bitmap),
}

struct Bitmap {
    pages: Box<[u8]>,
    bits: Box<[[u64; 4]]>,
}

impl UnicodeSet {
    fn new(ranges: &[ClassUnicodeRange]) -> Self {
        let first = ranges.partition_point(|r| r.end().is_ascii());
        let non_ascii = &ranges[first..];
        if non_ascii.len() >= 64 {
            // Include ASCII so a mixed field needs only one lookup per character.
            if let Some(bitmap) = Bitmap::new(ranges) {
                return Self::Bitmap(bitmap);
            }
        }
        Self::Ranges(non_ascii.into())
    }
}

impl Bitmap {
    fn new(ranges: &[ClassUnicodeRange]) -> Option<Self> {
        let mut pages = vec![0; ranges.last()?.end() as usize / 256 + 1];
        let mut bits = vec![[0; 4], [u64::MAX; 4]];
        for r in ranges {
            let start = r.start() as usize;
            let end = r.end() as usize;
            let covered = &mut pages[..=end / 256];
            for (page, index) in covered.iter_mut().enumerate().skip(start / 256) {
                let lo = start.saturating_sub(page * 256);
                let hi = (end - page * 256).min(255);
                if lo == 0 && hi == 255 {
                    *index = 1;
                    continue;
                }
                // Sorted, disjoint ranges can share a partial page.
                if *index == 0 {
                    // Fall back to ranges if the class needs too many partial pages.
                    *index = u8::try_from(bits.len()).ok()?;
                    bits.push([0; 4]);
                }
                let words = &mut bits[*index as usize][..=hi / 64];
                for (i, word) in words.iter_mut().enumerate().skip(lo / 64) {
                    let first = lo.saturating_sub(i * 64);
                    let last = (hi - i * 64).min(63);
                    *word |= (u64::MAX << first) & (u64::MAX >> (63 - last));
                }
            }
        }
        Some(Self {
            pages: pages.into(),
            bits: bits.into(),
        })
    }

    #[inline]
    fn contains(&self, c: char) -> bool {
        let point = c as usize;
        let Some(&page) = self.pages.get(point / 256) else {
            return false;
        };
        let word = self.bits[page as usize][point / 64 % 4];
        word & (1u64 << (point % 64)) != 0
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
    use super::{character_class, FieldFilter, UnicodeSet};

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
    fn unicode_bitmap_agrees_with_ranges_across_all_planes() {
        for pattern in [r"\w", r"\d", r"\W", r"[\p{L}\p{N}]"] {
            let filter = FieldFilter::compile(&format!("({pattern}+)")).unwrap();
            let UnicodeSet::Bitmap(bitmap) = filter.unicode else {
                panic!("expected a bitmap for {pattern}");
            };
            let mut class = character_class(pattern, false).unwrap();
            class.union(&character_class(pattern, true).unwrap());
            let mut ranges = class.ranges().iter().peekable();
            for c in '\0'..=char::MAX {
                while ranges.peek().is_some_and(|r| r.end() < c) {
                    ranges.next();
                }
                let expected = ranges.peek().is_some_and(|r| r.start() <= c);
                assert_eq!(bitmap.contains(c), expected, "{pattern} {c:?}");
            }
        }
    }

    #[test]
    fn fragmented_classes_fall_back_to_ranges_without_wrapping_page_indices() {
        // Two indices are reserved for empty and full pages.
        let mut chars: String = (0..254)
            .map(|i| char::from_u32(0x20000 + i * 256 + i).unwrap())
            .collect();
        let bitmap = FieldFilter::compile(&format!("([{chars}]+)")).unwrap();
        chars.push('\u{2fefe}');
        let fallback = FieldFilter::compile(&format!("([{chars}]+)")).unwrap();
        assert!(matches!(bitmap.unicode, UnicodeSet::Bitmap(_)));
        assert!(matches!(fallback.unicode, UnicodeSet::Ranges(_)));
        for (i, c) in chars.chars().enumerate() {
            assert_eq!(bitmap.rejects(&c.to_string()), i == 254);
            assert!(!fallback.rejects(&c.to_string()));
            let next = char::from_u32(c as u32 + 1).unwrap();
            assert!(fallback.rejects(&next.to_string()));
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
