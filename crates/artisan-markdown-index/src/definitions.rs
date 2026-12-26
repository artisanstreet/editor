use pulldown_cmark::{BrokenLink, CowStr, Event, LinkType, Tag};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

const LINEAR_LOOKUPS: usize = 32;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Definition {
    pub(crate) label: String,
    pub(crate) start: usize,
    pub(crate) destination: Arc<str>,
    pub(crate) title: Arc<str>,
}

impl Definition {
    fn resolution(&self) -> (&str, &str, &str) {
        (&self.label, &self.destination, &self.title)
    }
}

pub(crate) fn merged(known: &[Definition], found: Vec<Definition>) -> Arc<[Definition]> {
    if found.is_empty() {
        return Arc::from(known);
    }
    if known.is_empty() && found.len() == 1 {
        return found.into();
    }
    let (unique, added) = {
        let find = lookup(known, found.len());
        let mut seen = HashSet::with_capacity(found.len());
        let unique: Vec<_> = found
            .iter()
            .map(|entry| {
                (known.is_empty() || find(&entry.label).is_none())
                    && seen.insert(entry.label.as_str())
            })
            .collect();
        (unique, seen.len())
    };
    if known.is_empty() && added == found.len() {
        return found.into();
    }
    let mut entries = Vec::with_capacity(known.len() + added);
    entries.extend_from_slice(known);
    entries.extend(
        found
            .into_iter()
            .zip(unique)
            .filter_map(|(entry, first)| first.then_some(entry)),
    );
    entries.into()
}

pub(crate) fn folded(text: &str) -> String {
    let mut folded = String::with_capacity(text.len());
    for word in text.split_whitespace() {
        if !folded.is_empty() {
            folded.push(' ');
        }
        for character in word.chars() {
            if character == 'ı' {
                folded.push(character);
            } else {
                folded.extend(character.to_uppercase().flat_map(char::to_lowercase));
            }
        }
    }
    folded
}

fn lookup<'a>(known: &'a [Definition], queries: usize) -> impl Fn(&str) -> Option<&'a Definition> {
    let by_label = (queries > LINEAR_LOOKUPS).then(|| {
        known
            .iter()
            .map(|entry| (entry.label.as_str(), entry))
            .collect::<HashMap<_, _>>()
    });
    move |label| match &by_label {
        Some(index) => index.get(label).copied(),
        None => known.iter().find(|entry| entry.label == label),
    }
}

pub(crate) fn resolve<'a>(
    known: &[Definition],
    link: &BrokenLink<'_>,
) -> Option<(CowStr<'a>, CowStr<'a>)> {
    if known.is_empty() {
        return None;
    }
    let label = folded(&link.reference);
    known
        .iter()
        .find(|definition| definition.label == label)
        .map(|definition| {
            (
                CowStr::from(definition.destination.to_string()),
                CowStr::from(definition.title.to_string()),
            )
        })
}

const fn defined(kind: LinkType) -> LinkType {
    match kind {
        LinkType::ReferenceUnknown => LinkType::Reference,
        LinkType::CollapsedUnknown => LinkType::Collapsed,
        LinkType::ShortcutUnknown => LinkType::Shortcut,
        LinkType::Inline
        | LinkType::Reference
        | LinkType::Collapsed
        | LinkType::Shortcut
        | LinkType::Autolink
        | LinkType::Email
        | LinkType::WikiLink { .. } => kind,
    }
}

pub(crate) fn as_defined(mut event: Event<'_>) -> Event<'_> {
    if let Event::Start(Tag::Link { link_type, .. } | Tag::Image { link_type, .. }) = &mut event {
        *link_type = defined(*link_type);
    }
    event
}

pub(crate) fn redefined(known: &[Definition], found: &[Definition]) -> bool {
    if known.is_empty() || found.is_empty() {
        return false;
    }
    let find = lookup(known, found.len());
    found.iter().any(|definition| {
        find(&definition.label).is_some_and(|other| other.resolution() != definition.resolution())
    })
}

pub(crate) fn changed_labels<'a>(
    before: &'a [Definition],
    after: &'a [Definition],
) -> Vec<&'a str> {
    let shared = before
        .iter()
        .zip(after)
        .take_while(|(old, new)| old.resolution() == new.resolution())
        .count();
    let missing = |from: &'a [Definition], other: &'a [Definition]| {
        let entries = from.split_at(shared).1;
        let present = (entries.len() > LINEAR_LOOKUPS).then(|| {
            other
                .iter()
                .map(Definition::resolution)
                .collect::<HashSet<_>>()
        });
        entries
            .iter()
            .filter(move |entry| match &present {
                Some(set) => !set.contains(&entry.resolution()),
                None => !other
                    .iter()
                    .any(|known| known.resolution() == entry.resolution()),
            })
            .map(|entry| entry.label.as_str())
    };
    missing(before, after)
        .chain(missing(after, before))
        .collect()
}

pub(crate) fn may_refer(text: &str, labels: &[&str], nested: bool) -> bool {
    if labels.is_empty() || !text.contains('[') {
        return false;
    }
    let text = folded(text);
    labels
        .iter()
        .any(|label| nested && label.contains(' ') || text.contains(label))
}
