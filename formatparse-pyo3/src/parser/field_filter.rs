//! Reject impossible values before the full matcher allocates captures.
use fancy_regex::Expr;
use regex_syntax::hir::{Class, HirKind};

/// One repeated character class with optional fixed ASCII literals. This filter
/// never accepts a match, so the regex still determines captures and spans.
pub(super) struct FieldFilter {
    prefix: usize,
    suffix: usize,
    minimum: usize,
    maximum: usize,
    ascii_only: bool,
    allowed: u128,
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
        // Case folding can remove characters from a negated class as well
        // as add them to a positive one (including non-ASCII folds).
        let (plain, plain_ascii) = class_mask(inner, false)?;
        let (folded, folded_ascii) = class_mask(inner, true)?;
        Some(Self {
            prefix: literal_width(&parts[..index])?,
            suffix: literal_width(&parts[index + 1..])?,
            minimum: *lo,
            maximum: *hi,
            ascii_only: plain_ascii && folded_ascii,
            allowed: plain | folded,
        })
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
        // Repetition bounds count characters. An ASCII-only class cannot
        // match a wider value. Otherwise require proof of maximum + 1
        // characters before rejecting on length alone.
        if width > self.maximum && (self.ascii_only || value[..=self.maximum].is_ascii()) {
            return true;
        }
        value.iter().take(32).any(|&c| {
            if c.is_ascii() {
                self.allowed & (1 << c) == 0
            } else {
                self.ascii_only
            }
        })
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

fn class_mask(pattern: &str, fold: bool) -> Option<(u128, bool)> {
    let hir = regex_syntax::ParserBuilder::new()
        .case_insensitive(fold)
        .build()
        .parse(pattern)
        .ok()?;
    let HirKind::Class(Class::Unicode(class)) = hir.kind() else {
        return None;
    };
    let mut mask = 0;
    for range in class.ranges() {
        for c in range.start() as u32..=(range.end() as u32).min(127) {
            mask |= 1u128 << c;
        }
    }
    Some((mask, class.is_ascii()))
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
