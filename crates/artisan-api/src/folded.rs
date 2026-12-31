use icu_casemap::CaseMapper;
use icu_normalizer::DecomposingNormalizerBorrowed;
use icu_normalizer::properties::CanonicalCombiningClassMapBorrowed;
use std::borrow::Cow;
use std::ops::Range;

#[must_use]
pub fn needle(text: &str) -> Cow<'_, str> {
    let nfd = DecomposingNormalizerBorrowed::new_nfd();
    match CaseMapper::new().fold_string(text) {
        Cow::Borrowed(value) => nfd.normalize(value),
        Cow::Owned(value) => Cow::Owned(match nfd.normalize(&value) {
            Cow::Borrowed(_) => value,
            Cow::Owned(decomposed) => decomposed,
        }),
    }
}

#[must_use]
pub fn text(text: &str) -> String {
    fold_clusters(text, |_, _| ())
}

fn fold_clusters(text: &str, mut mark: impl FnMut(Range<usize>, usize)) -> String {
    if text.is_ascii() {
        return text.to_ascii_lowercase();
    }
    let classes = CanonicalCombiningClassMapBorrowed::new();
    let mut starts = text
        .char_indices()
        .filter(|(offset, character)| *offset == 0 || classes.get_u8(*character) == 0)
        .map(|(offset, _)| offset)
        .peekable();
    let mut folded = String::with_capacity(text.len());
    while let Some(start) = starts.next() {
        let end = starts.peek().copied().unwrap_or(text.len());
        let cluster = text
            .get(start..end)
            .expect("invariant: clusters start on character boundaries");
        if let [ascii] = cluster.as_bytes() {
            folded.push(char::from(ascii.to_ascii_lowercase()));
        } else {
            let mapped = needle(cluster);
            let at = folded.len();
            folded.push_str(&mapped);
            if mapped.len() != cluster.len() || mapped.chars().nth(1).is_some() {
                mark(at..folded.len(), end);
            }
        }
    }
    folded
}

#[derive(Debug)]
struct ClusterMapping {
    folded: Range<u32>,
    original_end: u32,
}

#[derive(Debug)]
pub struct Folded {
    text: String,
    mappings: Vec<ClusterMapping>,
}

impl Folded {
    #[must_use]
    pub fn new(original: &str) -> Self {
        let mut mappings = Vec::new();
        let offset =
            |i| u32::try_from(i).expect("invariant: a normalized search field fits in u32");
        let text = fold_clusters(original, |folded, end| {
            mappings.push(ClusterMapping {
                folded: offset(folded.start)..offset(folded.end),
                original_end: offset(end),
            });
        });
        Self { text, mappings }
    }

    fn original(&self, folded: usize) -> Option<usize> {
        let before = self
            .mappings
            .partition_point(|m| (m.folded.start as usize) < folded);
        match self.mappings.split_at(before).0.last() {
            None => Some(folded),
            Some(mapping) => folded
                .checked_sub(mapping.folded.end as usize)
                .map(|offset| mapping.original_end as usize + offset),
        }
    }

    #[must_use]
    pub fn find(&self, needle: &str) -> Option<Range<usize>> {
        if needle.is_empty() {
            return None;
        }
        let haystack = self.text.as_bytes();
        let finder = memchr::memmem::Finder::new(needle.as_bytes());
        let mut from = 0;
        while let Some(found) = haystack.get(from..).and_then(|rest| finder.find(rest)) {
            let at = from + found;
            if let (Some(start), Some(end)) = (self.original(at), self.original(at + needle.len()))
            {
                return Some(start..end);
            }
            from = at + 1;
        }
        None
    }
}
