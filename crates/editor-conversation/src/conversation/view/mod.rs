pub mod compaction;
pub mod factory;
pub mod motion;
pub mod navigator;
mod notice;
mod request;
pub mod resources;
pub mod reveal;
pub mod row_cache;
pub mod row_sources;
pub mod source_actions;
pub mod status;
pub mod transcript;
mod unread;
pub(crate) mod work;

use crate::conversation::adapter::{Action, RowModel};
use crate::conversation::disclosure::RowDisclosure;
use crate::conversation::fold::Row;
use aqua_ui::element::{Container, Element};
use aqua_ui::style::{Length, Style};
use aqua_ui::{AlignItems, JustifyContent};
use editor_ui::kit::{Divider, IconSize, Space};
use editor_ui::{form::Form, theme::ArtisanTheme};
use std::rc::Rc;

pub type Dispatch = Rc<dyn Fn(Action)>;

pub(crate) const COLUMN_MAX: f32 = 768.0;
pub(crate) const GUTTER: Space = Space::S24;
pub const FULL_CHAT_WIDTH: f32 = 2.0f32.mul_add(GUTTER.px(), COLUMN_MAX);
const CHAIN_INDENT: Space = Space::S24;
const CHAIN_RULE: f32 = 2.0;
const STATUS_TAIL: Space = Space::S8;
const EDGE_INSET: Space = Space::S2;
const COMPOSER_LIFT: Space = Space::S24;
const COMPOSER_LIFT_NARROW: Space = Space::S16;
const GUTTER_NARROW: Space = Space::S12;
const NARROW: f32 = 640.0;

const fn gutter(form: Form) -> Space {
    match form {
        Form::Desktop | Form::Short => GUTTER,
        Form::Narrow => GUTTER_NARROW,
    }
}

fn reading_width(viewport: f32, form: Form) -> f32 {
    2.0f32.mul_add(-gutter(form).px(), viewport.min(COLUMN_MAX))
}

fn strut(width: f32) -> Element {
    Container::new()
        .width(width)
        .style(Style::new().flex_shrink(0.0))
        .build()
}

fn spacer(height: f32) -> Element {
    Container::new()
        .width(Length::Pct(100.0))
        .height(height)
        .style(Style::new().flex_shrink(0.0))
        .build()
}

fn wrapped(text: aqua_ui::element::Text) -> Element {
    text.wrap(true)
        .style(
            Style::new()
                .width(Length::Pct(100.0))
                .min_width(Length::Pct(0.0)),
        )
        .build()
}

fn filling(content: Element) -> Element {
    Container::column()
        .style(Style::new().flex_grow(1.0).min_width(Length::Pct(0.0)))
        .child(content)
        .build()
}

fn guttered(content: Element, form: Form) -> Element {
    Container::row()
        .width(Length::Pct(100.0))
        .child(strut(gutter(form).px()))
        .child(filling(content))
        .child(strut(gutter(form).px()))
        .build()
}

pub fn scoped_dispatch(
    conversation: &crate::conversation::controller::Conversation,
    emit: Rc<dyn Fn(crate::conversation::adapter::ScopedAction)>,
) -> Option<Dispatch> {
    let scope = crate::conversation::adapter::ActionScope::new(conversation)?;
    Some(Rc::new(move |action| emit(scope.bind(action))))
}

pub(crate) fn row_frame(
    model: &RowModel,
    disclosure: RowDisclosure,
    held: bool,
    content: Option<Element>,
    theme: &ArtisanTheme,
) -> Element {
    row_frame_with_body_observer(model, disclosure, held, content, theme, None, None)
}

fn row_frame_with_body_observer(
    model: &RowModel,
    disclosure: RowDisclosure,
    held: bool,
    content: Option<Element>,
    theme: &ArtisanTheme,
    body_observer: Option<Rc<dyn Fn(aqua_core::Rect)>>,
    painted: Option<Rc<dyn Fn(aqua_core::Rect)>>,
) -> Element {
    if disclosure.deferred() {
        return spacer(model.end);
    }
    let gap = disclosure.gap.unwrap_or(model.gap);
    let chained = match model.row.semantic() {
        Row::WorkEntry { id, .. } => model
            .items
            .get(id)
            .is_some_and(|item| crate::conversation::activity::category(item).is_some()),
        Row::Text { slot, .. } => slot.is_card(),
        Row::Projected { .. }
        | Row::Work { .. }
        | Row::WorkHeader(_)
        | Row::Chain { .. }
        | Row::Prompt(_)
        | Row::Compaction(_)
        | Row::Failure(..)
        | Row::Notice(..)
        | Row::Image(_)
        | Row::Unread
        | Row::Status(_)
        | Row::AgentResult(_)
        | Row::AgentStatus(..) => false,
    };
    let content = content.map(|content| {
        if !chained {
            return content;
        }
        let rule = Container::new()
            .width(CHAIN_RULE)
            .style(Divider::guide(theme))
            .style(Style::new().absolute_at(
                Some((IconSize::Md.px() - CHAIN_RULE) / 2.0),
                Some(-gap),
                None,
                Some(0.0),
            ))
            .build();
        Container::row()
            .width(Length::Pct(100.0))
            .child(rule)
            .child(strut(CHAIN_INDENT.px()))
            .child(filling(content))
            .build()
    });
    let top = if content.is_some() && !held { gap } else { 0.0 };
    let tail = if content.is_some() && matches!(model.row, Row::Status(_)) {
        STATUS_TAIL.px()
    } else {
        0.0
    };
    let mut column = Container::column()
        .width(Length::Pct(100.0))
        .style(
            Style::new()
                .max_width(Length::Px(COLUMN_MAX))
                .flex_shrink(0.0)
                .align_self(aqua_ui::AlignSelf::CENTER),
        )
        .child(spacer(top));
    if let Some(content) = content {
        column = column.child(
            guttered(content, theme.form).with_key(transcript::content_key(&model.row.key())),
        );
    }
    column = column.child(spacer(tail));
    if let Some(observer) = body_observer {
        column = column.child(bounds_probe(observer));
    }
    let mut body = Container::column()
        .width(Length::Pct(100.0))
        .child(column.build());
    if let Some(painted) = painted {
        body = body.child(bounds_probe(painted));
    }
    if let Some(clip) = disclosure.clip {
        body = body.height(clip.height).clip(true).opacity(clip.opacity);
    } else if held {
        body = body.height(0.0).clip(true);
    }
    Container::column()
        .width(Length::Pct(100.0))
        .child(body.build())
        .child(spacer(model.end))
        .build()
}

fn bounds_probe(observer: Rc<dyn Fn(aqua_core::Rect)>) -> Element {
    aqua_ui::element::Canvas::new()
        .width(Length::Pct(100.0))
        .height(Length::Pct(100.0))
        .style(Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
        .on_observe(move |tree, node| {
            if let Some(bounds) = tree.pre_transform_rect(node) {
                observer(bounds);
            }
        })
        .build()
        .exclude_from_hit_testing()
}

fn measured_row_frame(
    model: &RowModel,
    disclosure: RowDisclosure,
    held: bool,
    content: Option<Element>,
    theme: &ArtisanTheme,
    body_observer: Rc<dyn Fn(aqua_core::Rect)>,
    painted: Rc<dyn Fn(aqua_core::Rect)>,
) -> Element {
    row_frame_with_body_observer(
        model,
        disclosure,
        held,
        content,
        theme,
        Some(body_observer),
        Some(painted),
    )
}

pub const TRANSCRIPT_FRAME: &str = "conversation-transcript-frame";

#[must_use]
pub fn composer_lift(viewport_width: f32) -> f32 {
    if viewport_width >= NARROW {
        COMPOSER_LIFT
    } else {
        COMPOSER_LIFT_NARROW
    }
    .px()
}

#[derive(Clone, Copy, Debug)]
pub struct Sheet {
    pub width: f32,
    pub form: Form,
}

pub fn thread_frame(
    transcript: Element,
    overlays: Vec<Element>,
    composer: Option<Element>,
    drawer: Option<Element>,
    sheet: Sheet,
    reveal: f32,
) -> Element {
    thread_layout(
        transcript,
        overlays,
        composer,
        drawer,
        sheet,
        Some(reveal),
        None,
    )
}

#[derive(Debug)]
pub struct TranscriptContour {
    pub lift: f32,
    pub open: Element,
    pub close: Element,
}

fn thread_layout(
    transcript: Element,
    overlays: Vec<Element>,
    composer: Option<Element>,
    drawer: Option<Element>,
    sheet: Sheet,
    opacity: Option<f32>,
    contour: Option<TranscriptContour>,
) -> Element {
    let mut body = Container::new()
        .width(Length::Pct(100.0))
        .height(Length::Pct(100.0))
        .clip(drawer.is_some());
    let (lift, open, close) = match contour {
        Some(contour) => (contour.lift, Some(contour.open), Some(contour.close)),
        None => (0.0, None, None),
    };
    let transcript = Container::new()
        .style(Style::new().absolute_at(
            Some(EDGE_INSET.px()),
            Some(EDGE_INSET.px() - lift),
            Some(EDGE_INSET.px()),
            Some(EDGE_INSET.px()),
        ))
        .clip(true)
        .opacity(opacity.unwrap_or(0.0))
        .children(open)
        .child(transcript)
        .children(close)
        .build()
        .with_key(TRANSCRIPT_FRAME);
    body = body.child(if opacity.is_some() {
        transcript
    } else {
        transcript.exclude_from_hit_testing().aria_hidden()
    });
    for overlay in overlays {
        body = body.child(overlay);
    }
    let mut root = Container::column()
        .width(Length::Pct(100.0))
        .height(Length::Pct(100.0))
        .child(body.build());
    if let Some(composer) = composer {
        let bottom = composer_lift(sheet.width);
        let column = Container::new()
            .width(Length::Pct(100.0))
            .style(Style::new().max_width(Length::Px(COLUMN_MAX)))
            .child(composer)
            .build();
        let shell = Container::row()
            .style(
                Style::new()
                    .absolute_at(Some(0.0), None, Some(0.0), Some(bottom))
                    .justify(JustifyContent::CENTER)
                    .align(AlignItems::CENTER),
            )
            .child(strut(gutter(sheet.form).px()))
            .child(column)
            .child(strut(gutter(sheet.form).px()))
            .build();
        root = root.child(shell);
    }
    root.children(drawer.map(|drawer| {
        Container::column()
            .style(Style::new().absolute_at(Some(0.0), Some(0.0), None, Some(0.0)))
            .child(drawer)
            .build()
    }))
    .build()
}

#[expect(
    clippy::too_many_arguments,
    reason = "the batched thread layout composes the row factory, viewport, overlays, composer and drawer"
)]
pub fn layout_batched_thread_element(
    conversation: &crate::conversation::controller::Conversation,
    estimated_height: f32,
    row: transcript::LayoutBatchedRowFactory,
    revision: transcript::RowRevision,
    viewport: Rc<dyn Fn(aqua_ui::collection_runtime::CollectionViewport)>,
    initial_height: transcript::InitialHeight,
    contour: TranscriptContour,
    mut overlays: Vec<Element>,
    composer: Option<Element>,
    drawer: Option<Element>,
    sheet: Sheet,
) -> Element {
    overlays.push(crate::conversation::announce::announcer(
        &crate::conversation::announce::current(conversation),
    ));
    let list = transcript::layout_batched_list(
        conversation,
        estimated_height,
        row,
        revision,
        viewport,
        initial_height,
    );
    thread_layout(
        list,
        overlays,
        composer,
        drawer,
        sheet,
        (!conversation.is_landing()).then(|| conversation.reveal(conversation.clock().now())),
        Some(contour),
    )
}
