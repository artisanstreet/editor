use pulldown_cmark::{BrokenLink, CowStr, Event, LinkType, Tag};
use std::sync::Arc;

#[derive(Clone, Debug)]
pub(crate) struct Definition {
    pub(crate) label: String,
    pub(crate) start: usize,
    pub(crate) destination: Arc<str>,
    pub(crate) title: Arc<str>,
}

impl Definition {
    fn resolves_like(&self, other: &Self) -> bool {
        self.label == other.label
            && self.destination == other.destination
            && self.title == other.title
    }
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
    found.iter().any(|definition| {
        known
            .iter()
            .any(|other| other.label == definition.label && !other.resolves_like(definition))
    })
}

pub(crate) fn changed_labels<'a>(
    before: &'a [Definition],
    after: &'a [Definition],
) -> Vec<&'a str> {
    let missing = |from: &'a [Definition], other: &'a [Definition]| {
        from.iter()
            .filter(|definition| !other.iter().any(|known| known.resolves_like(definition)))
            .map(|definition| definition.label.as_str())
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
