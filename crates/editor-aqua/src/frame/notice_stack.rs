use crate::ui::chrome::glide::{CubicBezier, Glide, Transition};
use crate::ui::kit::{
    Finish, HitArea, IconButton, IconButtonSize, IconSize, Space, Spaced, Surface, TextRole,
};
use crate::ui::text::illustrated::illustrated;
use crate::ui::theme::{ArtisanTheme, Oklch};
use aqua_core::{LiveRegion, Role};
use aqua_ui::AlignItems;
use aqua_ui::element::{Container, Element, Scroll};
use aqua_ui::style::{Length, Style};
use editor_assets::AssetId;
use std::rc::Rc;
use std::time::Duration;
use web_time::Instant;

const SLIDE: Transition = Transition {
    duration: Duration::from_millis(260),
    easing: CubicBezier::new(0.22, 1.0, 0.36, 1.0),
};
const PEEK: Space = Space::S6;
const GAP: Space = Space::S4;
const CARD_PADDING: Space = Space::S4;
const PEEKING: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Anchor {
    Top,
    Bottom,
}

pub type Act = Rc<dyn Fn()>;

pub struct Trailing {
    pub icon: AssetId,
    pub label: String,
    pub act: Act,
}

impl std::fmt::Debug for Trailing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Trailing")
            .field("label", &self.label)
            .finish_non_exhaustive()
    }
}

pub struct Notice {
    pub key: String,
    pub icon: AssetId,
    pub tint: Oklch,
    pub text: String,
    pub pictures: Vec<Option<aqua_core::ImageRef>>,
    pub open: Option<Act>,
    pub trailing: Trailing,
}

impl std::fmt::Debug for Notice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Notice")
            .field("key", &self.key)
            .field("text", &self.text)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub offset: f32,
    pub inset: f32,
    pub opacity: f32,
}

#[must_use]
pub fn place(index: usize, card: f32, spread: f32) -> Place {
    let depth = f32::from(u8::try_from(index.min(PEEKING)).unwrap_or(u8::MAX));
    #[expect(
        clippy::cast_precision_loss,
        reason = "a stack holds far fewer notices than f32 counts exactly"
    )]
    let opened = index as f32 * (card + GAP.px());
    let rest = depth * PEEK.px();
    let hidden = if index > PEEKING { 0.0 } else { 1.0 };
    Place {
        offset: (opened - rest).mul_add(spread, rest),
        inset: rest * (1.0 - spread),
        opacity: (1.0f32 - hidden).mul_add(spread, hidden),
    }
}

#[must_use]
pub fn height(count: usize, card: f32, spread: f32) -> f32 {
    count
        .checked_sub(1)
        .map_or(0.0, |last| place(last, card, spread).offset + card)
}

#[must_use]
pub fn card_height(theme: &ArtisanTheme) -> f32 {
    2.0f32.mul_add(CARD_PADDING.px(), button_size(theme).edge())
}

const fn button_size(theme: &ArtisanTheme) -> IconButtonSize {
    if theme.form.phone() {
        IconButtonSize::Md
    } else {
        IconButtonSize::Sm
    }
}

#[derive(Debug)]
pub struct Fan(Glide);

impl Default for Fan {
    fn default() -> Self {
        Self(Glide::Resting(0.0))
    }
}

impl Fan {
    #[must_use]
    pub fn spread_out(&self) -> bool {
        self.0.target() > 0.0
    }

    pub fn spread(&mut self, open: bool, now: Instant, reduced: bool) -> bool {
        if open == self.spread_out() {
            return false;
        }
        self.0 = self
            .0
            .retarget(if open { 1.0 } else { 0.0 }, now, SLIDE, reduced);
        true
    }

    pub fn tick(&mut self, now: Instant, reduced: bool) -> bool {
        if !self.0.running() {
            return false;
        }
        self.0 = if reduced {
            Glide::Resting(self.0.target())
        } else {
            self.0.settle(now)
        };
        true
    }

    #[must_use]
    pub fn moving(&self) -> bool {
        self.0.running()
    }
}

pub struct Stack {
    pub reserved: f32,
    pub overlay: Element,
}

impl std::fmt::Debug for Stack {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Stack")
            .field("reserved", &self.reserved)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Default)]
pub(crate) struct Stacks {
    pub(crate) drafts: Option<Stack>,
    pub(crate) offline: Option<Stack>,
}

pub struct Mounting {
    pub key: &'static str,
    pub label: &'static str,
    pub anchor: Anchor,
    pub spread: Rc<dyn Fn(bool)>,
}

impl std::fmt::Debug for Mounting {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Mounting")
            .field("key", &self.key)
            .finish_non_exhaustive()
    }
}

#[must_use]
pub fn stack(
    theme: &ArtisanTheme,
    notices: Vec<Notice>,
    fan: &Fan,
    mounting: &Mounting,
    now: Instant,
) -> Option<Stack> {
    if notices.is_empty() {
        return None;
    }
    let count = notices.len();
    let card = card_height(theme);
    let spread = fan.0.value(now, SLIDE);
    let anchored = |offset: f32, inset: f32| match mounting.anchor {
        Anchor::Top => Style::new().absolute_at(Some(inset), Some(offset), Some(inset), None),
        Anchor::Bottom => Style::new().absolute_at(Some(inset), None, Some(inset), Some(offset)),
    };
    let cards: Vec<Element> = notices
        .into_iter()
        .enumerate()
        .rev()
        .map(|(index, notice)| {
            let place = place(index, card, spread);
            let covered = index > 0 && spread <= 0.0;
            let element = notice_card(theme, notice).style(
                anchored(place.offset, place.inset)
                    .height(Length::Px(card))
                    .opacity(place.opacity),
            );
            if covered {
                element.exclude_from_hit_testing().aria_hidden()
            } else {
                element
            }
        })
        .collect();
    let folded = count > 1 && !fan.spread_out();
    let tail = height(count, card, 0.0) - card;
    let toggle = (count > 1 && (folded || theme.form.phone())).then(|| {
        let spread = Rc::clone(&mounting.spread);
        let label = if folded {
            format!("Show all {count}: {}", mounting.label)
        } else {
            format!("Fold {}", mounting.label)
        };
        HitArea::new(
            format!("{}-toggle", mounting.key),
            theme,
            Role::Button,
            label,
        )
        .on_activate(move || spread(folded))
        .build()
        .style(if folded {
            anchored(card, 0.0).height(Length::Px(tail))
        } else {
            anchored(height(count, card, 1.0), 0.0).height(Length::Px(PEEK.px()))
        })
    });
    let full = height(count, card, spread)
        + if folded || !theme.form.phone() {
            0.0
        } else {
            PEEK.px()
        };
    let pile = Container::column()
        .height(full)
        .style(Style::new().flex_shrink(0.0))
        .children(cards)
        .children(toggle)
        .build();
    let hover = Rc::clone(&mounting.spread);
    let phone = theme.form.phone();
    let edge = match mounting.anchor {
        Anchor::Top => Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), None),
        Anchor::Bottom => Style::new().absolute_at(Some(0.0), None, Some(0.0), Some(0.0)),
    };
    let overlay = Scroll::new()
        .layout("column")
        .preserve_offset(true)
        .style(edge.max_height(Length::Pct(100.0)))
        .child(pile)
        .build()
        .with_key(mounting.key)
        .debug_selector(mounting.key)
        .role(Role::Group)
        .aria_label(mounting.label)
        .aria_live(LiveRegion::Polite)
        .on_hover_change(move |inside| {
            if !phone {
                hover(inside);
            }
        });
    Some(Stack {
        reserved: full + Space::S8.px(),
        overlay,
    })
}

fn notice_card(theme: &ArtisanTheme, notice: Notice) -> Element {
    let Notice {
        key,
        icon,
        tint,
        text,
        pictures,
        open,
        trailing,
    } = notice;
    let act = trailing.act;
    let button = IconButton::new(
        format!("{key}-act"),
        *theme,
        trailing.icon,
        trailing.label,
        button_size(theme),
        Finish::Plain,
    )
    .within(Surface::Inset)
    .muted()
    .on_activate(move |_| act())
    .build();
    let words = Container::row()
        .spaced(Space::S8)
        .style(
            Style::new()
                .align(AlignItems::CENTER)
                .flex_grow(1.0)
                .flex_shrink(1.0)
                .min_width(Length::Px(0.0)),
        )
        .child(
            IconSize::Sm
                .glyph(icon, tint.to_reference_paint())
                .style(Style::new().flex_shrink(0.0)),
        )
        .child(
            illustrated(TextRole::Label, theme, &text, &pictures)
                .wrap(false)
                .overflow(aqua_text::overflow::OverflowMode::EndEllipsis)
                .build()
                .style(
                    Style::new()
                        .flex_grow(1.0)
                        .flex_shrink(1.0)
                        .min_width(Length::Px(0.0)),
                ),
        )
        .build();
    let words = match open {
        Some(open) => words.child(
            HitArea::new(format!("{key}-open"), theme, Role::Button, text)
                .on_activate(move || open())
                .build()
                .style(Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0))),
        ),
        None => words,
    };
    let row = Container::row()
        .padded(CARD_PADDING)
        .spaced(Space::S4)
        .style(
            Style::new()
                .align(AlignItems::CENTER)
                .height(Length::Pct(100.0)),
        )
        .child(Container::new().build())
        .child(words)
        .child(button)
        .build();
    Surface::Inset
        .build(theme, vec![row])
        .style(crate::ui::kit::surface::stack_shadow(theme))
        .with_key(key)
}
