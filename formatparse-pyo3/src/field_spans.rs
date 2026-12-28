//! Capture offsets shared by eager, deferred and batched matches.

use std::collections::{hash_map::Entry, HashMap};

type Span = (usize, usize);

#[derive(Clone, Debug)]
enum Captures {
    Single(Span),
    Repeated { spans: Vec<Span>, joined: bool },
}

pub(crate) enum Occurrence {
    First,
    Last,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct FieldSpans(HashMap<String, Captures>);

impl FieldSpans {
    pub(crate) fn with_capacity(count: usize) -> Self {
        Self(HashMap::with_capacity(count))
    }

    pub(crate) fn record(&mut self, key: String, span: Span, date_fragment: bool) {
        match self.0.entry(key) {
            Entry::Vacant(entry) => {
                if !date_fragment {
                    entry.insert(Captures::Single(span));
                }
            }
            Entry::Occupied(entry) => {
                let captures = entry.into_mut();
                match captures {
                    Captures::Single(first) => {
                        // Allocate only on a second occurrence. Leave room for
                        // common three-part fields such as year, month and day.
                        let mut spans = Vec::with_capacity(4);
                        spans.extend([*first, span]);
                        *captures = Captures::Repeated {
                            spans,
                            joined: date_fragment,
                        };
                    }
                    Captures::Repeated { spans, .. } => spans.push(span),
                }
            }
        }
    }

    /// Split datetimes always cover the full range of their fragments.
    pub(crate) fn primary(&self, occurrence: Occurrence) -> impl Iterator<Item = (&String, Span)> {
        self.0.iter().map(move |(name, captures)| {
            let span = match captures {
                Captures::Single(span) => *span,
                Captures::Repeated { spans, joined } => {
                    let last = spans[spans.len() - 1];
                    if *joined {
                        (spans[0].0, last.1)
                    } else {
                        match occurrence {
                            Occurrence::First => spans[0],
                            Occurrence::Last => last,
                        }
                    }
                }
            };
            (name, span)
        })
    }

    pub(crate) fn occurrences(&self, name: &str) -> &[Span] {
        match self.0.get(name) {
            Some(Captures::Single(span)) => std::slice::from_ref(span),
            Some(Captures::Repeated { spans, .. }) => spans,
            None => &[],
        }
    }

    pub(crate) fn groups_mut(&mut self) -> impl ExactSizeIterator<Item = &mut [Span]> {
        self.0.values_mut().map(|captures| match captures {
            Captures::Single(span) => std::slice::from_mut(span),
            Captures::Repeated { spans, .. } => spans.as_mut_slice(),
        })
    }

    pub(crate) fn add_offset(&mut self, offset: usize) {
        for (start, end) in self.groups_mut().flatten() {
            *start += offset;
            *end += offset;
        }
    }
}
