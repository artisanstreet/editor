use crate::ui::text::slice::slice;
use aqua_core::{HslTextColor, Role, Transform2D};
use aqua_text::{TextStyle, style::FontFeature};
use aqua_ui::{
    AlignItems, JustifyContent,
    element::{Container, Element, Text},
    style::{Axis, Length, Style},
};

use std::cell::Cell;
use std::rc::Rc;

const ROLL_SECONDS: f64 = 0.33;
const ROLL_STAGGER_SECONDS: f64 = 0.04;
const SWAP_SECONDS: f64 = 0.15;
const SWAP_RISE_PX: f32 = 4.0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WordMotion {
    Still,
    Roll { from: String, up: bool },
    Extend { kept: usize },
    Enter,
}

#[derive(Clone, Debug)]
pub struct PhraseWord {
    pub text: String,
    pub motion: WordMotion,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum PhraseFit {
    #[default]
    Whole,
    Cut {
        words: usize,
        at: f32,
        end: f32,
    },
}

fn phrase_fit(edges: &[f32], available: f32, ellipsis: f32) -> PhraseFit {
    match edges.last() {
        Some(end) if *end > available + 0.5 => {
            let words = edges
                .iter()
                .take_while(|edge| **edge + ellipsis <= available)
                .count();
            let at = words.checked_sub(1).map_or(0.0, |last| edges[last]);
            PhraseFit::Cut {
                words,
                at,
                end: at + ellipsis,
            }
        }
        _ => PhraseFit::Whole,
    }
}

#[derive(Clone)]
pub struct PhraseOverflow {
    pub fit: Rc<Cell<PhraseFit>>,
    pub refit: Option<Rc<dyn Fn()>>,
}

impl std::fmt::Debug for PhraseOverflow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PhraseOverflow").finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug)]
pub enum PhraseFrame {
    Reduced,
    Settled,
    Animated(f64),
}

#[derive(Debug, Default)]
pub struct PhraseMotion {
    current: Vec<String>,
    previous: Vec<String>,
    changed: Option<f64>,
    initialized: bool,
    fit: Rc<Cell<PhraseFit>>,
}

impl PhraseMotion {
    pub fn fit(&self) -> Rc<Cell<PhraseFit>> {
        Rc::clone(&self.fit)
    }

    pub fn words(&mut self, text: &str, frame: PhraseFrame) -> (Option<Vec<PhraseWord>>, bool) {
        let now = match frame {
            PhraseFrame::Animated(now) => Some(now),
            PhraseFrame::Settled | PhraseFrame::Reduced => None,
        };
        let words: Vec<String> = text.split(' ').map(str::to_owned).collect();
        if !self.initialized {
            self.current.clone_from(&words);
            self.previous.clone_from(&words);
            self.initialized = true;
        }
        if self.current != words {
            if matches!(self.fit.get(), PhraseFit::Cut { words: kept, .. } if words.len() < kept) {
                self.fit.set(PhraseFit::Whole);
            }
            self.previous = std::mem::replace(&mut self.current, words);
            self.changed = now;
        }
        if matches!(frame, PhraseFrame::Reduced) {
            self.changed = None;
            return (None, false);
        }
        let elapsed = self
            .changed
            .zip(now)
            .map(|(started, now)| (now - started).max(0.0))
            .filter(|elapsed| *elapsed < 0.66);
        if elapsed.is_none() {
            self.changed = None;
        }
        let previous = if elapsed.is_some() {
            &self.previous
        } else {
            &self.current
        };
        let words = self
            .current
            .iter()
            .enumerate()
            .map(|(index, text)| PhraseWord {
                text: text.clone(),
                motion: word_motion(previous.get(index).map(String::as_str), text),
            })
            .collect();
        (Some(words), self.changed.is_some())
    }
}

fn word_motion(previous: Option<&str>, word: &str) -> WordMotion {
    let Some(previous) = previous else {
        return WordMotion::Enter;
    };
    if previous == word {
        return WordMotion::Still;
    }
    if let (Some((from_suffix, from_value)), Some((to_suffix, to_value))) =
        (number_word(previous), number_word(word))
        && from_suffix == to_suffix
    {
        return WordMotion::Roll {
            from: previous.to_owned(),
            up: to_value >= from_value,
        };
    }
    if word.starts_with(previous) {
        return WordMotion::Extend {
            kept: previous.len(),
        };
    }
    WordMotion::Enter
}

fn number_word(word: &str) -> Option<(&str, u64)> {
    if matches!(word, "a" | "an") {
        return Some(("", 1));
    }
    let end = word
        .char_indices()
        .find(|(_, character)| !character.is_ascii_digit())
        .map_or(word.len(), |(index, _)| index);
    if end == 0 {
        return None;
    }
    let (digits, suffix) = word.split_at(end);
    Some((suffix, digits.parse().ok()?))
}

fn label(text: String, typography: &TextStyle, color: HslTextColor) -> Element {
    Text::new(text)
        .text_style(typography.clone())
        .hsl_color(color)
        .style(Style::new().flex_shrink(0.0))
        .build()
}

fn mask(start: bool) -> Element {
    aqua_ui::element::Canvas::new()
        .style(Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
        .scroll_stable()
        .on_paint(move |bounds| {
            vec![if start {
                aqua_core::DisplayItem::PushContentMask { bounds }
            } else {
                aqua_core::DisplayItem::PopClip
            }]
        })
        .build()
}

pub fn retained_phrase_or_text(
    words: Option<&[PhraseWord]>,
    text: String,
    mut typography: TextStyle,
    color: HslTextColor,
    line_height: f32,
    overflow: PhraseOverflow,
) -> Element {
    let Some(words) = words else {
        return Text::new(text)
            .text_style(typography)
            .hsl_color(color)
            .overflow(aqua_text::overflow::OverflowMode::EndEllipsis)
            .style(
                Style::new()
                    .min_width(Length::Px(0.0))
                    .max_height(Length::Px(line_height)),
            )
            .build();
    };
    typography.font_features = vec![FontFeature {
        tag: *b"tnum",
        value: 1,
    }];
    let (shown, ellipsis_at, row_style) = match overflow.fit.get() {
        PhraseFit::Whole => (words.len(), None, Style::new()),
        PhraseFit::Cut { words, at, end } => {
            (words, Some(at), Style::new().max_width(Length::Px(end)))
        }
    };
    let mut row = Container::new()
        .style(
            row_style
                .axis(Axis::Row)
                .align(AlignItems::CENTER)
                .min_width(Length::Px(0.0)),
        )
        .child(
            fitting_mask(words.len(), overflow)
                .with_key("mask-start")
                .aria_hidden(),
        );
    for (index, word) in words.iter().enumerate() {
        if index > 0 {
            row = row.child(
                label(" ".to_owned(), &typography, color)
                    .with_key(format!("space-{index}"))
                    .aria_hidden(),
            );
        }
        let content = match &word.motion {
            WordMotion::Still
                if word
                    .text
                    .chars()
                    .any(|character| character.is_ascii_digit()) =>
            {
                retained_columns(&word.text, &typography, color)
            }
            WordMotion::Still => label(word.text.clone(), &typography, color),
            WordMotion::Enter => retained_enter(word.text.clone(), &typography, color),
            WordMotion::Extend { kept } => {
                retained_extension(&word.text, *kept, &typography, color)
            }
            WordMotion::Roll { from, up } => {
                retained_odometer(from, &word.text, *up, line_height, &typography, color)
            }
        };
        let style = Style::new().flex_shrink(0.0);
        row = row.child(
            Container::new()
                .style(if index < shown {
                    style
                } else {
                    style.opacity(0.0)
                })
                .child(content)
                .build()
                .with_key(format!("word-{index}"))
                .aria_hidden(),
        );
    }
    row.child(
        label("\u{2026}".to_owned(), &typography, color)
            .style(
                Style::new()
                    .absolute_at(Some(ellipsis_at.unwrap_or(0.0)), Some(0.0), None, None)
                    .opacity(if ellipsis_at.is_some() { 1.0 } else { 0.0 }),
            )
            .with_key("ellipsis")
            .aria_hidden(),
    )
    .child(mask(false).with_key("mask-end").aria_hidden())
    .build()
    .role(Role::Text)
    .aria_label(text)
}

fn fitting_mask(count: usize, overflow: PhraseOverflow) -> Element {
    aqua_ui::element::Canvas::new()
        .style(Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
        .scroll_stable()
        .on_paint(|bounds| vec![aqua_core::DisplayItem::PushContentMask { bounds }])
        .on_prepaint(move |tree, node| {
            let Some(row) = tree.get(node).and_then(|record| record.parent) else {
                return;
            };
            let (Some(bounds), Some(record)) = (tree.rect(row), tree.get(row)) else {
                return;
            };
            let rect = |index: usize| {
                record
                    .children
                    .get(index)
                    .and_then(|child| tree.rect(*child))
            };
            let edges: Option<Vec<f32>> = (0..count)
                .map(|word| rect(1 + 2 * word).map(|rect| rect.x + rect.w - bounds.x))
                .collect();
            let (Some(edges), Some(ellipsis)) = (edges, rect(2 * count)) else {
                return;
            };
            let slack = record
                .parent
                .and_then(|line| Some((tree.rect(line)?, tree.get(line)?)))
                .map_or(0.0, |(line, siblings)| {
                    let used = siblings
                        .children
                        .iter()
                        .filter_map(|child| tree.rect(*child))
                        .map(|rect| rect.x + rect.w)
                        .fold(line.x, f32::max);
                    (line.x + line.w - used).max(0.0)
                });
            let fit = phrase_fit(&edges, bounds.w + slack, ellipsis.w);
            if overflow.fit.replace(fit) != fit
                && let Some(refit) = &overflow.refit
            {
                refit();
            }
        })
        .build()
}

fn retained_enter(text: String, typography: &TextStyle, color: HslTextColor) -> Element {
    use aqua_ui::motion::{Easing, Motion, Presence};
    let key = format!("enter-{text}");
    Container::new()
        .style(Style::new().flex_shrink(0.0))
        .presence(
            Presence::new()
                .enter(Motion::tween(SWAP_SECONDS, Easing::EaseInOut))
                .slide(0.0, SWAP_RISE_PX),
        )
        .child(label(text, typography, color))
        .build()
        .with_key(key)
}

fn retained_extension(
    word: &str,
    kept: usize,
    typography: &TextStyle,
    color: HslTextColor,
) -> Element {
    let kept = kept.min(word.len());
    Container::new()
        .style(Style::new().flex_shrink(0.0))
        .child(label(word.to_owned(), typography, color).style(Style::new().opacity(0.0)))
        .child(
            Container::row()
                .style(Style::new().absolute_at(Some(0.0), Some(0.0), None, None))
                .child(label(slice(word, ..kept).to_owned(), typography, color))
                .child(retained_enter(
                    slice(word, kept..).to_owned(),
                    typography,
                    color,
                ))
                .build(),
        )
        .build()
}

fn retained_column(from_right: usize, content: Element) -> Element {
    Container::new()
        .style(Style::new().flex_shrink(0.0))
        .child(content)
        .build()
        .with_key(format!("column-{from_right}"))
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Segment {
    Digit(char),
    Run(String),
}

impl Segment {
    fn text(&self) -> String {
        match self {
            Self::Digit(digit) => digit.to_string(),
            Self::Run(run) => run.clone(),
        }
    }
}

fn segments(word: &str) -> Vec<Segment> {
    let model = aqua_text::TextModel::new(word);
    let mut segments: Vec<Segment> = Vec::new();
    let mut at = 0;
    while at < word.len() {
        let next = model.next_grapheme(at);
        let cluster = slice(word, at..next);
        match (cluster.chars().next(), segments.last_mut()) {
            (Some(digit), _) if cluster.len() == 1 && digit.is_ascii_digit() => {
                segments.push(Segment::Digit(digit));
            }
            (_, Some(Segment::Run(run))) => run.push_str(cluster),
            _ => segments.push(Segment::Run(cluster.to_owned())),
        }
        at = next;
    }
    segments
}

fn retained_columns(text: &str, typography: &TextStyle, color: HslTextColor) -> Element {
    let segments = segments(text);
    let count = segments.len();
    let mut row = Container::row().style(Style::new().flex_shrink(0.0));
    for (column, segment) in segments.iter().enumerate() {
        row = row.child(retained_column(
            count - 1 - column,
            label(segment.text(), typography, color),
        ));
    }
    row.build()
}

fn retained_odometer(
    from: &str,
    to: &str,
    up: bool,
    line_height: f32,
    typography: &TextStyle,
    color: HslTextColor,
) -> Element {
    let before = segments(from);
    let after = segments(to);
    let mut row = Container::row().style(Style::new().flex_shrink(0.0));
    for (column, target) in after.iter().enumerate() {
        let from_right = after.len() - 1 - column;
        let source = before
            .len()
            .checked_sub(1 + from_right)
            .map(|index| &before[index]);
        let content = match source {
            Some(source) if source == target => label(target.text(), typography, color),
            Some(source) => retained_reel(
                source,
                target,
                up,
                from_right,
                line_height,
                typography,
                color,
            ),
            None => retained_enter(target.text(), typography, color),
        };
        row = row.child(retained_column(from_right, content));
    }
    row.build()
}

fn retained_reel(
    source: &Segment,
    target: &Segment,
    up: bool,
    from_right: usize,
    line_height: f32,
    typography: &TextStyle,
    color: HslTextColor,
) -> Element {
    use aqua_ui::motion::{Easing, Motion, Presence};
    let cells = reel_cells(source, target, up);
    let steps = f32::from(u16::try_from(cells.len() - 1).unwrap_or(u16::MAX));
    let travel = steps * line_height;
    let (rest, slide) = if up {
        (-travel, travel)
    } else {
        (0.0, -travel)
    };
    let stagger = f64::from(u32::try_from(from_right).unwrap_or(0)) * ROLL_STAGGER_SECONDS;
    let key = format!("reel-{}-{}-{up}", source.text(), target.text());
    let strip = Container::new()
        .style(
            Style::new()
                .axis(Axis::Column)
                .absolute_at(Some(0.0), Some(0.0), Some(0.0), None)
                .transform(Transform2D::translate(0.0, rest)),
        )
        .presence(
            Presence::new()
                .enter(Motion::tween(ROLL_SECONDS + stagger, Easing::EaseOut))
                .slide(0.0, slide)
                .without_fade(),
        )
        .children(cells.into_iter().map(|cell| {
            Container::new()
                .height(line_height)
                .style(
                    Style::new()
                        .align(AlignItems::CENTER)
                        .justify(JustifyContent::CENTER),
                )
                .child(label(cell, typography, color))
                .build()
        }))
        .build()
        .with_key(key);
    Container::new()
        .height(line_height)
        .style(Style::new().flex_shrink(0.0))
        .child(mask(true))
        .child(label(target.text(), typography, color).style(Style::new().opacity(0.0)))
        .child(strip)
        .child(mask(false))
        .build()
}

fn reel_cells(source: &Segment, target: &Segment, up: bool) -> Vec<String> {
    let mut cells = vec![source.text()];
    if let (Segment::Digit(from), Segment::Digit(to)) = (source, target)
        && let (Some(from), Some(to)) = (from.to_digit(10), to.to_digit(10))
    {
        let step = if up { 1 } else { 9 };
        let mut digit = from;
        while digit != to {
            digit = (digit + step) % 10;
            cells.push(digit.to_string());
        }
    } else {
        cells.push(target.text());
    }
    if !up {
        cells.reverse();
    }
    cells
}

#[cfg(test)]
#[path = "../../tests/ui/phrase.rs"]
mod tests;
