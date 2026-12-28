use super::{ComposerAction, Dispatch};
use crate::composer::queue::{
    Direction, Editing, Focus, OpenMessage, Queue, Release, Reorder, Travel,
};
use aqua_core::{
    CursorIcon, InputEvent, Key, Modifiers, NamedKey, PointerButton, Role, Transform2D,
};
use aqua_text::overflow::OverflowMode;
use aqua_ui::{
    AlignItems, JustifyContent,
    element::{Container, Element, Scroll},
    input::{CaptureRequest, EventPhase, InputKind, InputResponse, RoutedEvent, RoutedInput},
    style::{Length, Style},
    tree::{ActionEvent, ActivationSource},
};
use artisan_api::{ItemId, QueuedMessage};
use editor_assets::AssetId;
use editor_ui::{
    carved::Carve,
    chrome::card::Surfaces,
    form::Form,
    kit::{
        Divider, Finish, IconButton, IconButtonSize, IconSize, KeySize, Radius, TextRole,
        control::bare_button, surface::Depth,
    },
    text::{
        editor::Mode,
        mount::{EditorController, EditorEvent},
    },
    theme::ArtisanTheme,
};
use std::{cell::RefCell, rc::Rc};

const ROWS_SHOWN: f32 = 4.5;
const ROW: f32 = 2.0f32.mul_add(super::surface::ACTION_CARD_MARGIN, KeySize::Md.edge());
pub(super) const ROWS: &str = "composer-queue-rows";
pub const EDITOR: &str = "composer-queued-editor";
const EDITOR_NAME: &str = "Queued message";

pub(super) fn slot_key(item: &ItemId) -> String {
    format!("composer-queued-{item}")
}

pub(super) fn row_key(item: &ItemId) -> String {
    format!("composer-queued-row-{item}")
}

pub(super) fn shifted(event: &ActionEvent) -> bool {
    match &event.source {
        Some(ActivationSource::Pointer { modifiers, .. }) => modifiers.contains(Modifiers::SHIFT),
        Some(ActivationSource::Keyboard(key)) => key.modifiers.contains(Modifiers::SHIFT),
        Some(ActivationSource::Touch { .. }) | None => false,
    }
}

#[must_use]
pub fn by_touch(theme: &ArtisanTheme) -> bool {
    cfg!(target_os = "ios") || theme.form == Form::Narrow
}

pub(super) fn button(theme: &ArtisanTheme, dispatch: Dispatch) -> Element {
    IconButton::new(
        "composer-queue",
        *theme,
        AssetId::ARTISAN_CLOCK,
        "Queue message",
        IconButtonSize::Md,
        Finish::Plain,
    )
    .on_activate(move |_| dispatch(ComposerAction::Queue))
    .build()
}

fn title(message: &QueuedMessage) -> String {
    let images = match message.images {
        0 => return message.preview.clone(),
        1 => "1 image".to_owned(),
        count => format!("{count} images"),
    };
    if message.preview.is_empty() {
        images
    } else {
        format!("{} ({images})", message.preview)
    }
}

fn row_height(theme: &ArtisanTheme) -> f32 {
    ROW.max(TextRole::Prose.line_px(theme))
}

fn stride(theme: &ArtisanTheme) -> f32 {
    row_height(theme) + Divider::Seam.height(theme)
}

fn gutter() -> Element {
    Container::new()
        .width(super::PROMPT_PADDING_X)
        .style(Style::new().flex_shrink(0.0))
        .build()
}

fn edge(child: Option<Element>) -> Element {
    Container::row()
        .width(ROW)
        .height(ROW)
        .style(
            Style::new()
                .flex_shrink(0.0)
                .align(AlignItems::CENTER)
                .justify(JustifyContent::CENTER),
        )
        .children(child)
        .build()
}

fn line(
    style: Style,
    leading: Option<Element>,
    text: Element,
    trailing: Option<Element>,
) -> Container {
    Container::row()
        .width(Length::Pct(100.0))
        .style(style.align(AlignItems::CENTER))
        .child(edge(leading))
        .child(
            Container::column()
                .style(
                    Style::new()
                        .width(Length::Px(0.0))
                        .min_width(Length::Px(0.0))
                        .flex_grow(1.0),
                )
                .child(text)
                .build(),
        )
        .child(edge(trailing))
}

struct List<'a> {
    theme: &'a ArtisanTheme,
    dispatch: &'a Dispatch,
    reorder: &'a Rc<RefCell<Reorder>>,
    order: Rc<[ItemId]>,
}

impl List<'_> {
    fn remove(&self, item: &ItemId) -> Element {
        let dispatch = Rc::clone(self.dispatch);
        let removed = item.clone();
        IconButton::new(
            format!("composer-queued-remove-{item}"),
            *self.theme,
            AssetId::TABLER_X,
            "Remove queued message",
            IconButtonSize::Md,
            Finish::Plain,
        )
        .muted()
        .on_activate(move |_| dispatch(ComposerAction::RemoveQueued(removed.clone())))
        .build()
    }

    fn resting(&self, message: &QueuedMessage) -> Element {
        let title = title(message);
        let dispatch = Rc::clone(self.dispatch);
        let item = message.id.clone();
        bare_button()
            .style(
                Style::new()
                    .width(Length::Pct(100.0))
                    .min_width(Length::Px(0.0))
                    .height(Length::Px(row_height(self.theme)))
                    .align(AlignItems::CENTER),
            )
            .child(gutter())
            .child(
                TextRole::Prose
                    .text(self.theme, title.clone())
                    .overflow(OverflowMode::EndEllipsis)
                    .style(
                        Style::new()
                            .min_width(Length::Px(0.0))
                            .flex_shrink(1.0)
                            .text_wrap(false),
                    )
                    .build(),
            )
            .child(gutter())
            .on_activate(move || dispatch(ComposerAction::EditQueued(item.clone())))
            .build()
            .with_key(format!("composer-queued-text-{}", message.id))
            .cursor(CursorIcon::Text)
            .focusable(true)
            .aria_label(title)
            .aria_description("Edit this queued message. Drag it, or press Alt+Up or Alt+Down, to change the order.")
    }

    fn editing(&self, open: &OpenMessage) -> Element {
        let item = open.original.id.clone();
        let (submit, submitted) = (Rc::clone(self.dispatch), item.clone());
        let editor = EditorController::from_shared(Rc::clone(&open.editor), move |event| {
            if matches!(event, EditorEvent::Submitted) {
                submit(ComposerAction::SaveQueued(submitted.clone(), Focus::Prompt));
            }
        });
        let (leave, left) = (Rc::clone(self.dispatch), item.clone());
        let discard = Rc::clone(self.dispatch);
        editor
            .element_with_chrome(Mode::Prompt, self.theme, EDITOR_NAME, true, false)
            .with_key(EDITOR)
            .on_focus_change(move |focused| {
                if !focused {
                    leave(ComposerAction::SaveQueued(left.clone(), Focus::Elsewhere));
                }
            })
            .on_input(InputKind::KeyDown, EventPhase::Bubble, move |event| {
                let RoutedInput::Native(InputEvent::KeyDown(key)) = &event.input else {
                    return InputResponse::default();
                };
                if key.key != Key::Named(NamedKey::Escape) {
                    return InputResponse::default();
                }
                discard(ComposerAction::DiscardQueued(item.clone()));
                InputResponse {
                    stop_propagation: true,
                    ..InputResponse::handled()
                }
            })
    }

    fn slot(&self, message: &QueuedMessage, editing: &Editing) -> Element {
        let item = &message.id;
        let reorder = self.reorder.borrow();
        let open = match editing {
            Editing::Open(open) if open.original.id == *item => Some(open),
            Editing::Open(_) | Editing::Opening(_) | Editing::Closed => None,
        };
        let row = if reorder.lifted() == Some(item) {
            Container::new().height(row_height(self.theme)).build()
        } else {
            let text = open.map_or_else(|| self.resting(message), |open| self.editing(open));
            let style = Style::new().transform(Transform2D::translate(0.0, reorder.shift(item)));
            line(style, None, text, Some(self.remove(item)))
                .build()
                .with_key(row_key(item))
        };
        let slot = Container::column()
            .width(Length::Pct(100.0))
            .style(Style::new().flex_shrink(0.0))
            .child(row)
            .children(
                (self.order.last() != Some(item)).then(|| Divider::Seam.build(self.theme, 0.0)),
            )
            .build()
            .with_key(slot_key(item));
        if open.is_some() {
            slot
        } else {
            self.draggable(slot, item).cursor(if reorder.dragging() {
                CursorIcon::Grabbing
            } else {
                CursorIcon::Grab
            })
        }
    }

    fn draggable(&self, slot: Element, item: &ItemId) -> Element {
        let slot = [
            InputKind::PointerDown,
            InputKind::PointerMove,
            InputKind::PointerUp,
            InputKind::PointerCancel,
        ]
        .into_iter()
        .fold(slot, |slot, kind| {
            let reorder = Rc::clone(self.reorder);
            let dispatch = Rc::clone(self.dispatch);
            let order = Rc::clone(&self.order);
            let item = item.clone();
            let stride = stride(self.theme);
            slot.on_input(kind, EventPhase::Bubble, move |event| {
                drag(event, &reorder, &item, &order, stride, &dispatch)
            })
        });
        let dispatch = Rc::clone(self.dispatch);
        let item = item.clone();
        slot.on_input(InputKind::KeyDown, EventPhase::Bubble, move |event| {
            let RoutedInput::Native(InputEvent::KeyDown(key)) = &event.input else {
                return InputResponse::default();
            };
            let direction = match key.key {
                Key::Named(NamedKey::Up) if key.modifiers == Modifiers::ALT => Direction::Earlier,
                Key::Named(NamedKey::Down) if key.modifiers == Modifiers::ALT => Direction::Later,
                Key::Named(_) | Key::Char(_) => return InputResponse::default(),
            };
            dispatch(ComposerAction::NudgeQueued(item.clone(), direction));
            InputResponse {
                stop_propagation: true,
                ..InputResponse::handled()
            }
        })
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "the lifted row takes the composer's own surface with the field radius, which no kit surface pairs"
    )]
    fn lifted(&self, message: &QueuedMessage, index: usize) -> Element {
        let shift = self.reorder.borrow().shift(&message.id);
        let radius = Radius::Field.px();
        let style = Style::new()
            .absolute_at(
                Some(0.0),
                Some(super::rows(index) * stride(self.theme)),
                Some(0.0),
                None,
            )
            .radius(Length::Px(radius))
            .background_paint(Depth::Raised.paint(self.theme, Surfaces::of(self.theme).inner))
            .transform(Transform2D::translate(0.0, shift));
        line(
            style,
            None,
            self.resting(message),
            Some(self.remove(&message.id)),
        )
        .child(Carve::of(self.theme).outline().layer(radius))
        .build()
        .with_key(row_key(&message.id))
        .exclude_from_hit_testing()
    }
}

fn drag(
    event: &RoutedEvent,
    reorder: &RefCell<Reorder>,
    item: &ItemId,
    order: &[ItemId],
    stride: f32,
    dispatch: &Dispatch,
) -> InputResponse {
    let RoutedInput::Native(input) = &event.input else {
        return InputResponse::default();
    };
    if let InputEvent::PointerDown(pointer, PointerButton::Primary) = input {
        reorder.borrow_mut().press(
            pointer.contact,
            item.clone(),
            pointer.position,
            event.bounds,
        );
        return InputResponse::default();
    }
    if let InputEvent::PointerMove(pointer) = input {
        if pointer.buttons & 1 == 0 {
            reorder.borrow_mut().cancel(pointer.contact);
            return InputResponse::default();
        }
        let travel = reorder.borrow_mut().travel(
            pointer.contact,
            pointer.position,
            event.bounds,
            order,
            stride,
        );
        return match travel {
            Travel::Pass => InputResponse::default(),
            Travel::Lifted => {
                dispatch(ComposerAction::QueueLifted);
                InputResponse::capture()
            }
            Travel::Following => InputResponse::handled(),
        };
    }
    if let InputEvent::PointerUp(pointer, PointerButton::Primary) = input {
        let release = reorder.borrow_mut().release(pointer.contact);
        dispatch(match release {
            Release::Pass => return InputResponse::default(),
            Release::Returned => ComposerAction::QueueLifted,
            Release::Placed(placement) => ComposerAction::PlaceQueued(placement),
        });
        return InputResponse {
            pointer_capture: CaptureRequest::Release,
            ..InputResponse::handled()
        };
    }
    if let InputEvent::PointerCancel { contact } = input
        && reorder.borrow_mut().cancel(*contact)
    {
        dispatch(ComposerAction::QueueLifted);
    }
    InputResponse::default()
}

fn heading(theme: &ArtisanTheme) -> Element {
    let clock = IconSize::Md.glyph(
        AssetId::ARTISAN_CLOCK,
        theme.colors.text_muted.to_reference_paint(),
    );
    let label = Container::row()
        .child(gutter())
        .child(
            TextRole::Label
                .text(theme, "Queued Messages")
                .hsl_color(theme.colors.text_muted.to_reference_text_color())
                .wrap(false)
                .build(),
        )
        .build();
    Container::column()
        .width(Length::Pct(100.0))
        .child(line(Style::new(), Some(clock), label, None).build())
        .child(Divider::Seam.build(theme, 0.0))
        .build()
        .with_key("composer-queue-heading")
}

pub(super) fn list(
    theme: &ArtisanTheme,
    messages: &[QueuedMessage],
    queue: &Queue,
    dispatch: &Dispatch,
) -> Option<Element> {
    if messages.is_empty() {
        return None;
    }
    let list = List {
        theme,
        dispatch,
        reorder: &queue.reorder,
        order: messages.iter().map(|message| message.id.clone()).collect(),
    };
    let lifted = messages
        .iter()
        .enumerate()
        .find(|(_, message)| queue.reorder.borrow().lifted() == Some(&message.id))
        .map(|(index, message)| list.lifted(message, index));
    let rows = Container::column()
        .width(Length::Pct(100.0))
        .children(
            messages
                .iter()
                .map(|message| list.slot(message, &queue.editing)),
        )
        .children(lifted)
        .build();
    Some(
        Container::column()
            .width(Length::Pct(100.0))
            .child(heading(theme))
            .child(
                Scroll::new()
                    .width(Length::Pct(100.0))
                    .style(Style::new().max_height(Length::Px(stride(theme) * ROWS_SHOWN)))
                    .child(rows)
                    .build()
                    .with_key(ROWS),
            )
            .child(Divider::Seam.build(theme, 0.0))
            .build()
            .with_key("composer-queued")
            .role(Role::Group)
            .aria_label("Queued Messages"),
    )
}

pub(super) fn grips(count: usize, slot: aqua_core::Rect, at: aqua_core::Point) -> bool {
    let whole = super::rows(count) <= ROWS_SHOWN;
    slot.contains(at) && (whole || at.x < slot.x + ROW)
}
