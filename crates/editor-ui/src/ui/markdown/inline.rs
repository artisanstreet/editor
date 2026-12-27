use super::Span;
use crate::ui::text::slice::slice;
use std::ops::Range;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct InlineLink {
    pub(crate) range: Range<usize>,
    pub(crate) destination: String,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum InlineLayer {
    Code { in_link: bool },
    Emphasis,
    Strong { in_link: bool },
    Link,
    Command,
    Mention(artisan_mentions::MentionKind),
    MentionSigil(artisan_mentions::MentionKind),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct FlatInline {
    pub(crate) source: String,
    pub(super) breaks: Vec<Range<usize>>,
    pub(crate) runs: Vec<(Range<usize>, usize)>,
    pub(crate) chains: Vec<Vec<InlineLayer>>,
    pub(crate) links: Vec<InlineLink>,
    pub(crate) code_ranges: Vec<Range<usize>>,
    pub(crate) file_icons: Vec<(usize, (editor_assets::AssetId, editor_assets::AssetId))>,
    pub(crate) file_slots: Vec<Range<usize>>,
    pub(crate) mention_slots: Vec<MentionSlot>,
    pub(crate) image_slots: Vec<(Range<usize>, usize)>,
    pub(crate) swatches: bool,
    pub(crate) colors: Vec<InlineColor>,
}

pub(super) const WRAP: &str = "\u{200b}";

pub(super) fn wrap_offsets(starts: impl Iterator<Item = usize>) -> Vec<usize> {
    starts
        .enumerate()
        .map(|(passed, start)| start - passed * WRAP.len())
        .collect()
}

pub(super) fn wrapped(wraps: &[usize], range: Range<usize>) -> Range<usize> {
    range.start + wraps.partition_point(|at| *at <= range.start) * WRAP.len()
        ..range.end + wraps.partition_point(|at| *at < range.end) * WRAP.len()
}

#[must_use]
pub fn find_folded(text: &str, needle: &str) -> Option<Range<usize>> {
    use artisan_api::folded::Folded;
    if needle.is_empty() {
        return None;
    }
    if !text.contains(WRAP) || needle.contains(WRAP) {
        return Folded::new(text).find(needle);
    }
    let found = Folded::new(&text.replace(WRAP, "")).find(needle)?;
    let offsets = wrap_offsets(text.match_indices(WRAP).map(|(start, _)| start));
    Some(wrapped(&offsets, found))
}

pub(super) fn wrap_tokens(source: &str, output: &mut String, breaks: &mut Vec<Range<usize>>) {
    use unicode_segmentation::UnicodeSegmentation;
    for word in source.split_inclusive(char::is_whitespace) {
        if word.len() <= 16 || word.graphemes(true).nth(16).is_none() {
            output.push_str(word);
            continue;
        }
        for (index, cluster) in word.graphemes(true).enumerate() {
            if index > 0 && index % 6 == 0 && !cluster.starts_with(char::is_whitespace) {
                let start = output.len();
                output.push_str(WRAP);
                breaks.push(start..output.len());
            }
            output.push_str(cluster);
        }
    }
}

#[must_use]
pub fn wrapping_label(text: &str) -> String {
    let mut rendered = String::with_capacity(text.len());
    wrap_tokens(text, &mut rendered, &mut Vec::new());
    rendered
}

impl FlatInline {
    fn push_text(&mut self, text: &str) {
        wrap_tokens(text, &mut self.source, &mut self.breaks);
    }
}

const IMAGE_SLOT: char = '\u{fffc}';
pub(crate) const SWATCH_SLOT: &str = "\u{2060}\u{2003}\u{2060}";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MentionSlot {
    pub(crate) sigil: Range<usize>,
    pub(crate) kind: artisan_mentions::MentionKind,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct InlineColor {
    pub(crate) range: Range<usize>,
    pub(crate) slot: Range<usize>,
    pub(crate) value: String,
    pub(crate) alone: bool,
}

pub(crate) fn flatten_inline_with_swatches(spans: &[Span]) -> FlatInline {
    let mut flat = FlatInline {
        swatches: true,
        ..FlatInline::default()
    };
    let mut chain = Vec::new();
    flatten(spans, &mut chain, &mut flat, false);
    flat
}

fn push_swatch(flat: &mut FlatInline, value: &str, alone: bool) -> Range<usize> {
    let start = flat.source.len();
    flat.source.push_str(SWATCH_SLOT);
    let slot = start..flat.source.len();
    if alone {
        flat.colors.push(InlineColor {
            range: slot.clone(),
            slot: slot.clone(),
            value: value.to_owned(),
            alone,
        });
    }
    slot
}

fn push_prose(flat: &mut FlatInline, text: &str, chain: &[InlineLayer]) {
    let colors = if flat.swatches {
        crate::ui::media::color::color_ranges(text, &[])
    } else {
        Vec::new()
    };
    let mut cursor = 0;
    for color in colors {
        let start = flat.source.len();
        flat.push_text(slice(text, cursor..color.start));
        let end = flat.source.len();
        emit(flat, start, end, chain);
        push_swatch(flat, slice(text, color.clone()), true);
        cursor = color.end;
    }
    let start = flat.source.len();
    flat.push_text(slice(text, cursor..));
    let end = flat.source.len();
    emit(flat, start, end, chain);
}

fn push_code(flat: &mut FlatInline, code: &str, chain: &mut Vec<InlineLayer>, in_link: bool) {
    let colors = if flat.swatches && !in_link {
        let whole = 0..code.len();
        crate::ui::media::color::color_ranges(code, std::slice::from_ref(&whole))
    } else {
        Vec::new()
    };
    if let [only] = colors.as_slice()
        && slice(code, only.clone()) == code.trim()
    {
        push_swatch(flat, code.trim(), true);
        return;
    }
    let start = flat.source.len();
    let mut cursor = 0;
    for color in colors {
        flat.push_text(slice(code, cursor..color.start));
        let slot = push_swatch(flat, slice(code, color.clone()), false);
        flat.source.push_str(slice(code, color.clone()));
        flat.colors.push(InlineColor {
            range: slot.start..flat.source.len(),
            slot,
            value: slice(code, color.clone()).to_owned(),
            alone: false,
        });
        cursor = color.end;
    }
    flat.push_text(slice(code, cursor..));
    let end = flat.source.len();
    if start < end {
        flat.code_ranges.push(start..end);
    }
    chain.push(InlineLayer::Code { in_link });
    emit(flat, start, end, chain);
    chain.pop();
}

fn emit(flat: &mut FlatInline, start: usize, end: usize, chain: &[InlineLayer]) {
    if start >= end || chain.is_empty() {
        return;
    }
    let id = flat
        .chains
        .iter()
        .position(|known| known == chain)
        .unwrap_or_else(|| {
            flat.chains.push(chain.to_vec());
            flat.chains.len() - 1
        });
    if let Some((last_range, last_id)) = flat.runs.last_mut()
        && *last_id == id
        && last_range.end == start
    {
        last_range.end = end;
        return;
    }
    flat.runs.push((start..end, id));
}

fn flatten(spans: &[Span], chain: &mut Vec<InlineLayer>, flat: &mut FlatInline, in_link: bool) {
    for span in spans {
        match span {
            Span::Text(inline) | Span::Html(inline) => {
                if matches!(span, Span::Text(_))
                    && !in_link
                    && let Some(linked) = bare_url_spans(inline)
                {
                    flatten(&linked, chain, flat, true);
                    continue;
                }
                if in_link {
                    let start = flat.source.len();
                    flat.push_text(inline);
                    let end = flat.source.len();
                    emit(flat, start, end, chain);
                } else {
                    push_prose(flat, inline, chain);
                }
            }
            Span::Code(code) => push_code(flat, code, chain, in_link),
            Span::Command(command) => {
                chain.push(InlineLayer::Command);
                let start = flat.source.len();
                flat.push_text(command);
                let end = flat.source.len();
                emit(flat, start, end, chain);
                chain.pop();
            }
            Span::MentionLead { kind, name } => push_mention(flat, *kind, name, chain),
            Span::Image { .. }
            | Span::MentionTail {
                kind: artisan_mentions::MentionKind::Image(_),
                ..
            } => {}
            Span::MentionTail { kind, text } => {
                chain.push(InlineLayer::Mention(*kind));
                let start = flat.source.len();
                flat.push_text(text);
                let end = flat.source.len();
                emit(flat, start, end, chain);
                chain.pop();
            }
            Span::Emphasis(inner) => {
                chain.push(InlineLayer::Emphasis);
                flatten(inner, chain, flat, in_link);
                chain.pop();
            }
            Span::Strong(inner) => {
                chain.push(InlineLayer::Strong { in_link });
                flatten(inner, chain, flat, in_link);
                chain.pop();
            }
            Span::Link { label, destination } => {
                if is_openable_link_destination(destination) {
                    flatten_link(label, destination, chain, flat);
                } else {
                    flatten(label, chain, flat, in_link);
                }
            }
        }
    }
}

fn push_mention(
    flat: &mut FlatInline,
    kind: artisan_mentions::MentionKind,
    name: &str,
    chain: &mut Vec<InlineLayer>,
) {
    let start = flat.source.len();
    if let artisan_mentions::MentionKind::Image(index) = kind {
        flat.source.push(IMAGE_SLOT);
        let end = flat.source.len();
        flat.image_slots.push((start..end, index));
        flat.mention_slots.push(MentionSlot {
            sigil: start..end,
            kind,
        });
        chain.push(InlineLayer::MentionSigil(kind));
        emit(flat, start, end, chain);
        chain.pop();
        return;
    }
    flat.source.push(kind.sigil());
    let sigil_end = flat.source.len();
    flat.push_text(name);
    let end = flat.source.len();
    flat.mention_slots.push(MentionSlot {
        sigil: start..sigil_end,
        kind,
    });
    chain.push(InlineLayer::MentionSigil(kind));
    emit(flat, start, sigil_end, chain);
    chain.pop();
    chain.push(InlineLayer::Mention(kind));
    emit(flat, sigil_end, end, chain);
    chain.pop();
}

fn flatten_link(
    label: &[Span],
    destination: &str,
    chain: &mut Vec<InlineLayer>,
    flat: &mut FlatInline,
) {
    let start = flat.source.len();
    chain.push(InlineLayer::Link);
    if let Some(path) = file_link_path(destination)
        && flat.swatches
    {
        let slot_start = flat.source.len();
        flat.source.push_str(SWATCH_SLOT);
        flat.source.push('\u{00a0}');
        flat.file_slots.push(slot_start..flat.source.len());
        flat.file_icons.push((
            slot_start + '\u{2060}'.len_utf8(),
            crate::ui::icon::file_icon(&path),
        ));
    }
    flatten(label, chain, flat, true);
    chain.pop();
    let end = flat.source.len();
    if start < end {
        flat.links.push(InlineLink {
            range: start..end,
            destination: destination.to_owned(),
        });
    }
}

#[must_use]
pub fn bare_url_ranges(text: &str) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let mut cursor = 0;
    while cursor < text.len() {
        let Some(relative) = slice(text, cursor..).find("http") else {
            break;
        };
        let start = cursor + relative;
        cursor = start + 4;
        let scheme = if slice(text, start..).starts_with("https://") {
            "https://".len()
        } else if slice(text, start..).starts_with("http://") {
            "http://".len()
        } else {
            continue;
        };
        let authority = slice(text, start + scheme..)
            .find(|c: char| {
                c.is_whitespace() || matches!(c, '/' | '?' | '#' | '<' | '>' | '"' | '\'' | '`')
            })
            .unwrap_or(text.len() - start - scheme);
        if authority == 0
            || slice(text, ..start)
                .chars()
                .next_back()
                .is_some_and(|c| c.is_alphanumeric() || c == '_')
        {
            continue;
        }
        let tail = slice(text, start..);
        let mut end = tail.len();
        let mut balance = [0isize; 3];
        let enclosed = slice(text, ..start).ends_with('(');
        for (at, ch) in tail.char_indices() {
            if ch.is_whitespace()
                || matches!(ch, '<' | '>' | '"' | '\'' | '`')
                || (enclosed && ch == ')' && balance[0] == 0)
            {
                end = at;
                break;
            }
            for (index, (open, close)) in [('(', ')'), ('[', ']'), ('{', '}')].iter().enumerate() {
                if ch == *open {
                    balance[index] -= 1;
                }
                if ch == *close {
                    balance[index] += 1;
                }
            }
        }
        while let Some(last) = slice(tail, ..end).chars().next_back() {
            let closer = [')', ']', '}'].iter().position(|close| *close == last);
            if matches!(last, '.' | ',' | ';' | ':' | '!' | '?') {
                end -= last.len_utf8();
            } else if let Some(index) = closer.filter(|index| balance[*index] > 0) {
                balance[index] -= 1;
                end -= last.len_utf8();
            } else {
                break;
            }
        }
        let destination = slice(tail, ..end);
        let authority = destination
            .split_once("://")
            .map_or_default(|(_, rest)| rest.split(['/', '?', '#']).next().unwrap_or_default());
        if authority.is_empty() || !is_openable_link_destination(destination) {
            continue;
        }
        ranges.push(start..start + end);
        cursor = start + end;
    }
    ranges
}

fn bare_url_spans(text: &str) -> Option<Vec<Span>> {
    let ranges = bare_url_ranges(text);
    if ranges.is_empty() {
        return None;
    }
    let mut result = Vec::new();
    let mut consumed = 0;
    for range in ranges {
        if consumed < range.start {
            result.push(Span::Text(slice(text, consumed..range.start).to_owned()));
        }
        let destination = slice(text, range.clone());
        result.push(Span::Link {
            label: vec![Span::Text(destination.to_owned())],
            destination: destination.to_owned(),
        });
        consumed = range.end;
    }
    if consumed < text.len() {
        result.push(Span::Text(slice(text, consumed..).to_owned()));
    }
    Some(result)
}

fn is_openable_link_destination(destination: &str) -> bool {
    let lower = destination.to_ascii_lowercase();
    lower.starts_with("https://")
        || lower.starts_with("http://")
        || lower.starts_with("mailto:")
        || file_link_path(destination).is_some()
}

#[cfg(target_arch = "wasm32")]
pub(super) fn file_link_path(_destination: &str) -> Option<std::path::PathBuf> {
    None
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn file_link_path(destination: &str) -> Option<std::path::PathBuf> {
    let path = if destination.to_ascii_lowercase().starts_with("file:") {
        let url = url::Url::parse(destination).ok()?;
        if url.host_str().is_some_and(|host| host != "localhost") {
            return None;
        }
        url.to_file_path().ok()?
    } else {
        let path = destination.split('#').next()?;
        let mut path = path;
        for _ in 0..2 {
            if let Some((base, line)) = path.rsplit_once(':')
                && !line.is_empty()
                && line.bytes().all(|byte| byte.is_ascii_digit())
            {
                path = base;
            }
        }
        std::path::PathBuf::from(path)
    };
    let raw = destination.split('#').next().unwrap_or_default();
    let has_scheme = !is_drive_path(raw)
        && raw.split_once(':').is_some_and(|(prefix, _)| {
            !prefix.contains(['/', '\\'])
                && !prefix.is_empty()
                && prefix
                    .bytes()
                    .next()
                    .is_some_and(|b| b.is_ascii_alphabetic())
                && prefix
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
        });
    (!path.as_os_str().is_empty()
        && !destination.starts_with("//")
        && (!has_scheme
            || destination.to_ascii_lowercase().starts_with("file:")
            || raw.split_once(':').is_some_and(|(_, suffix)| {
                !suffix.is_empty()
                    && suffix
                        .split(':')
                        .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
            })))
    .then_some(path)
}

#[cfg(not(target_arch = "wasm32"))]
fn is_drive_path(raw: &str) -> bool {
    matches!(
        raw.as_bytes(),
        [drive, b':', b'/' | b'\\', ..] if drive.is_ascii_alphabetic()
    )
}
