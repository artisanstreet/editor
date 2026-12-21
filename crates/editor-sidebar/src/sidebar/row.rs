use artisan_api::Thread;

use editor_core::hosts::HostId;
use editor_core::screen::DraggedThread;

use super::list::{RowData, RowState};
use editor_ui::kit::{IconSize, TextRole, control::link::gradient_label};

const STATE_DOT: f32 = 6.0;
const ENGINE_SLOT: f32 = 16.0;
const DRAG_PREVIEW_WIDTH: f32 = 260.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuAction {
    Settle { observed_seq: artisan_api::Seq },
    Rename,
    MarkUnread,
    Archive,
}

pub(crate) fn menu_actions(row: &RowData, thread: &Thread) -> Vec<MenuAction> {
    let mut actions = Vec::new();
    if row.settleable {
        actions.push(MenuAction::Settle {
            observed_seq: thread.activity_seq,
        });
    }
    actions.push(MenuAction::Rename);
    if !thread.is_unread() && thread.activity_seq != 0 {
        actions.push(MenuAction::MarkUnread);
    }
    actions.push(MenuAction::Archive);
    actions
}

pub fn opens_aqua_keyboard_menu(event: &aqua_core::KeyEvent) -> bool {
    match event.key {
        aqua_core::Key::Named(aqua_core::NamedKey::ContextMenu) => true,
        aqua_core::Key::Named(aqua_core::NamedKey::Function(10)) => {
            event.modifiers.contains(aqua_core::Modifiers::SHIFT)
        }
        aqua_core::Key::Char(_) | aqua_core::Key::Named(_) => false,
    }
}

pub(crate) fn drag(host: HostId, thread: &Thread) -> Option<DraggedThread> {
    let title = thread
        .title
        .as_ref()
        .filter(|title| artisan_mentions::valid_thread_title(title))?;
    Some(DraggedThread {
        host,
        thread: thread.id.clone(),
        title: title.clone(),
    })
}

const fn state_label(state: RowState) -> &'static str {
    match state {
        RowState::Idle => "",
        RowState::Working => "Working",
        RowState::Waiting => "Needs answer",
        RowState::Unread => "Unread",
        RowState::Failed => "Failed",
        RowState::Parked => "Waiting to pick up",
    }
}

pub(crate) fn rename_value(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

#[derive(Debug)]
pub struct RowVisuals {
    pub title: aqua_ui::element::Element,
    pub subtitle: aqua_ui::element::Element,
    pub project_mark: aqua_ui::element::Element,
    pub engine: aqua_ui::element::Element,
    pub dot: Option<aqua_ui::element::Element>,
}

pub(crate) type TruncatedText = std::rc::Rc<
    dyn Fn(String, TextRole, aqua::style::HslTextColor, String) -> aqua_ui::element::Element,
>;
pub(crate) type WorkingPulse =
    std::rc::Rc<dyn Fn(aqua_ui::element::Element) -> aqua_ui::element::Element>;

#[must_use]
pub fn indicator(
    theme: &editor_ui::theme::ArtisanTheme,
    state: RowState,
) -> Option<aqua_ui::element::Element> {
    let tone = match state {
        RowState::Idle => None,
        RowState::Working => Some(theme.colors.text),
        RowState::Waiting => Some(theme.colors.needs_answer),
        RowState::Unread => Some(theme.colors.unread),
        RowState::Failed => Some(theme.colors.red.solid),
        RowState::Parked => Some(theme.colors.amber.solid),
    };
    tone.map(state_dot)
}

fn state_dot(color: editor_ui::theme::Oklch) -> aqua_ui::element::Element {
    aqua_ui::element::Container::new()
        .width(STATE_DOT)
        .height(STATE_DOT)
        .radius(STATE_DOT / 2.0)
        .style(
            aqua_ui::style::Style::new()
                .flex_shrink(0.0)
                .background_paint(aqua::style::BackgroundPaint::Solid(
                    color.to_reference_paint(),
                )),
        )
        .build()
}

fn marked_text(
    theme: &editor_ui::theme::ArtisanTheme,
    text: &str,
    matched: &[std::ops::Range<usize>],
    role: TextRole,
    color: editor_ui::theme::Oklch,
    selector: String,
) -> aqua_ui::element::Element {
    use editor_ui::chrome::card::POLAR_INK;
    let style = role.style(theme);
    let channels = |color: editor_ui::theme::Oklch| {
        let color = color.to_reference_text_color();
        [
            color.hue_degrees,
            color.saturation,
            color.lightness,
            color.alpha,
        ]
    };
    let plain =
        |text: &str| aqua_text::StyledSpan::new(text, style.clone()).hsl_color(channels(color));
    let mut spans = Vec::new();
    let mut at = 0;
    for range in matched {
        let Some(marked) = text.get(range.clone()).filter(|_| range.start >= at) else {
            continue;
        };
        if let Some(before) = text
            .get(at..range.start)
            .filter(|before| !before.is_empty())
        {
            spans.push(plain(before));
        }
        spans.push(
            aqua_text::StyledSpan::new(marked, style.clone())
                .hsl_color(channels(POLAR_INK))
                .selection_background(),
        );
        at = range.end;
    }
    if let Some(rest) = text.get(at..).filter(|rest| !rest.is_empty()) {
        spans.push(plain(rest));
    }
    role.text(theme, text.to_owned())
        .spans(spans)
        .overflow(aqua_text::overflow::OverflowMode::EndEllipsis)
        .style(
            aqua_ui::style::Style::new()
                .min_width(aqua_ui::style::Length::Pct(0.0))
                .flex_shrink(1.0),
        )
        .build()
        .debug_selector(selector)
}

pub(crate) fn hit(
    theme: &editor_ui::theme::ArtisanTheme,
    data: &super::list::HitRow,
    activate: impl Fn() + 'static,
) -> aqua_ui::element::Element {
    use aqua_ui::element::Container;
    use aqua_ui::style::{Length, Style};
    use editor_ui::kit::RowItem;
    let selector = format!("sidebar-hit-{}", data.item);
    let body = Container::column()
        .style(Style::new().flex_grow(1.0).min_width(Length::Pct(0.0)))
        .child(marked_text(
            theme,
            &data.snippet,
            std::slice::from_ref(&data.matched),
            TextRole::Label,
            theme.colors.text,
            format!("{selector}-snippet"),
        ))
        .child(
            TextRole::Caption
                .text(theme, data.title.clone())
                .hsl_color(theme.colors.text_muted.to_reference_text_color())
                .overflow(aqua_text::overflow::OverflowMode::EndEllipsis)
                .style(Style::new().min_width(Length::Pct(0.0)).flex_shrink(1.0))
                .build(),
        )
        .build();
    RowItem::new(
        selector,
        *theme,
        super::geometry::ThreadLayout::Standalone.row(),
        super::geometry::LIST,
        format!("{} in {}", data.snippet, data.title),
    )
    .body(body)
    .on_activate(activate)
    .build()
}

pub(crate) fn visual_factory(
    theme: &editor_ui::theme::ArtisanTheme,
    truncate: TruncatedText,
    pulse: WorkingPulse,
) -> super::view::ThreadVisualFactory {
    use aqua_ui::element::Container;
    let theme = *theme;
    std::rc::Rc::new(move |data, image, forge| {
        let selector = format!("sidebar-thread-{}", data.id);
        let title_selector = format!("{selector}-title");
        let title = match (data.matched.as_slice(), data.selected) {
            ([], true) => gradient_label(&theme, &data.title).debug_selector(title_selector),
            ([], false) => truncate(
                data.title.clone(),
                TextRole::Label,
                theme.colors.text.to_reference_text_color(),
                title_selector,
            ),
            (matched, selected) => marked_text(
                &theme,
                &data.title,
                matched,
                TextRole::Label,
                if selected {
                    theme.colors.link
                } else {
                    theme.colors.text
                },
                title_selector,
            ),
        };
        let subtitle = truncate(
            data.subtitle.clone(),
            TextRole::Caption,
            theme.colors.text_muted.to_reference_text_color(),
            format!("{selector}-subtitle"),
        );
        let project_mark = editor_ui::project_mark::project_mark(
            image,
            &forge,
            IconSize::Sm,
            theme.colors.text_muted.to_reference_paint(),
        );
        let (engine_icon, engine_tint) = editor_ui::engine::engine_glyph(&theme, data.engine);
        let engine = IconSize::Sm
            .glyph(engine_icon, engine_tint.to_reference_paint())
            .aria_label(data.engine.display_name());
        let tone = match data.state {
            RowState::Idle => None,
            RowState::Working => Some(theme.colors.text),
            RowState::Waiting => Some(theme.colors.needs_answer),
            RowState::Unread => Some(theme.colors.unread),
            RowState::Failed => Some(theme.colors.red.solid),
            RowState::Parked => Some(theme.colors.amber.solid),
        };
        let dot = tone.map(|color| {
            let dot = state_dot(color);
            if data.state == RowState::Working {
                pulse(dot)
            } else {
                dot
            }
        });
        RowVisuals {
            title: Container::new()
                .width(aqua_ui::style::Length::Pct(100.0))
                .child(title)
                .build(),
            subtitle: Container::new()
                .style(
                    aqua_ui::style::Style::new()
                        .flex_grow(1.0)
                        .min_width(aqua_ui::style::Length::Pct(0.0)),
                )
                .child(subtitle)
                .build(),
            project_mark,
            engine,
            dot,
        }
    })
}

fn thread_item(
    data: &RowData,
    visuals: RowVisuals,
    layout: super::geometry::ThreadLayout,
    theme: &editor_ui::theme::ArtisanTheme,
) -> editor_ui::kit::RowItem {
    use aqua_ui::{
        AlignItems,
        element::Container,
        style::{Length, Style},
    };
    use editor_ui::kit::{RowItem, Space, Spaced};

    let body_style = Style::new().flex_grow(1.0).min_width(Length::Pct(0.0));
    let body = match layout {
        super::geometry::ThreadLayout::Grouped => Container::new()
            .style(body_style.align(AlignItems::CENTER))
            .child(
                Container::new()
                    .width(ENGINE_SLOT)
                    .style(Style::new().flex_shrink(0.0).align(AlignItems::CENTER))
                    .child(visuals.engine)
                    .build(),
            )
            .child(
                Container::new()
                    .style(Style::new().flex_grow(1.0).min_width(Length::Pct(0.0)))
                    .child(visuals.title)
                    .build(),
            ),
        super::geometry::ThreadLayout::Standalone => Container::column()
            .style(body_style)
            .child(visuals.title)
            .child(
                Container::new()
                    .width(Length::Pct(100.0))
                    .spaced(Space::S4)
                    .style(
                        Style::new()
                            .align(AlignItems::CENTER)
                            .min_width(Length::Pct(0.0)),
                    )
                    .child(visuals.project_mark)
                    .child(visuals.subtitle)
                    .build(),
            ),
    };
    let key = format!("sidebar-thread-{}", data.id);
    let row = layout.row();
    let item = RowItem::new(key, *theme, row, super::geometry::LIST, data.title.clone())
        .body(body.build());
    match visuals.dot {
        Some(dot) => item.trailing(dot),
        None => item,
    }
}

pub(super) struct Grip {
    pub contact: u64,
    pub payload: DraggedThread,
    pub instance: editor_core::HostInstance,
    pub offset: aqua_core::Point,
}

#[derive(Default)]
pub(super) enum Press {
    #[default]
    Idle,
    Waiting(u64),
    Held(Grip),
    Dragging(Grip),
}

pub(super) type ThreadPress = std::rc::Rc<std::cell::RefCell<Press>>;

#[expect(
    clippy::too_many_arguments,
    reason = "a thread row is built from its data, owning host instance, drag payload, visuals, layout, theme and emitter; the row wires pointer, drag, keyboard menu and context menu input on one element"
)]
pub(super) fn build(
    data: &RowData,
    host: HostId,
    instance: editor_core::HostInstance,
    drag: Option<(DraggedThread, ThreadPress)>,
    visuals: RowVisuals,
    layout: super::geometry::ThreadLayout,
    theme: &editor_ui::theme::ArtisanTheme,
    emit: &std::rc::Rc<dyn Fn(super::view::ViewAction)>,
) -> aqua_ui::element::Element {
    use super::view::ViewAction;
    use aqua_core::{InputEvent, PointerButton};
    use aqua_ui::input::{EventPhase, InputKind, InputResponse, RoutedInput};

    let open_host = host.clone();
    let open_thread = data.id.clone();
    let open = std::rc::Rc::clone(emit);
    let item = thread_item(data, visuals, layout, theme).on_activate(move || {
        open(ViewAction::OpenThread {
            host: open_host.clone(),
            instance,
            thread: open_thread.clone(),
        });
    });
    let pointer_host = host.clone();
    let pointer_thread = data.id.clone();
    let pointer_emit = std::rc::Rc::clone(emit);
    let key_host = host;
    let key_thread = data.id.clone();
    let key_emit = std::rc::Rc::clone(emit);
    item.build()
        .aria_selected(data.selected)
        .aria_description(format!(
            "{}; {}; Thread actions: Shift+F10",
            data.subtitle,
            state_label(data.state)
        ))
        .on_input(InputKind::KeyDown, EventPhase::Bubble, move |event| {
            if let RoutedInput::Native(InputEvent::KeyDown(key)) = &event.input
                && opens_aqua_keyboard_menu(key)
            {
                key_emit(ViewAction::OpenThreadMenu {
                    host: key_host.clone(),
                    instance,
                    thread: key_thread.clone(),
                    position: aqua_core::Point::new(event.bounds.x, event.bounds.bottom()),
                });
                InputResponse {
                    stop_propagation: true,
                    ..InputResponse::handled()
                }
            } else {
                InputResponse::default()
            }
        })
        .on_input(
            InputKind::PointerDown,
            EventPhase::Bubble,
            move |event| match &event.input {
                RoutedInput::Native(InputEvent::PointerDown(pointer, PointerButton::Secondary)) => {
                    pointer_emit(ViewAction::OpenThreadMenu {
                        host: pointer_host.clone(),
                        instance,
                        thread: pointer_thread.clone(),
                        position: pointer.position,
                    });
                    InputResponse {
                        stop_propagation: true,
                        ..InputResponse::handled()
                    }
                }
                RoutedInput::Native(InputEvent::PointerDown(pointer, PointerButton::Primary)) => {
                    if let Some((payload, press)) = &drag
                        && matches!(*press.borrow(), Press::Waiting(contact) if contact == pointer.contact)
                    {
                        press.replace(Press::Held(Grip {
                            contact: pointer.contact,
                            payload: payload.clone(),
                            instance,
                            offset: aqua_core::Point::new(
                                pointer.position.x - event.bounds.x,
                                pointer.position.y - event.bounds.y,
                            ),
                        }));
                    }
                    InputResponse::default()
                }
                RoutedInput::ClipboardPaste(_)
                | RoutedInput::ClipboardCut
                | RoutedInput::TextVertical { .. }
                | RoutedInput::TextMotion { .. }
                | RoutedInput::Native(_)
                | RoutedInput::PointerEnter(_)
                | RoutedInput::PointerLeave(_)
                | RoutedInput::TextPointer { .. }
                | RoutedInput::TextContext { .. }
                | RoutedInput::TextRangeActivated { .. }
                | RoutedInput::FilesDropped { .. }
                | RoutedInput::DragEnter { .. }
                | RoutedInput::DragOver { .. }
                | RoutedInput::DragLeave { .. }
                | RoutedInput::Drop { .. }
                | RoutedInput::DragEnd { .. } => InputResponse::default(),
            },
        )
}

pub(crate) fn drag_preview(
    title: &str,
    theme: &editor_ui::theme::ArtisanTheme,
) -> aqua_ui::element::Element {
    use aqua_ui::{
        AlignItems,
        element::Container,
        style::{Length, Style},
    };
    use editor_assets::AssetId;
    use editor_ui::kit::{Space, Spaced, Surface, TextRole, Tooltip};
    let content = Container::new()
        .spaced(Space::S8)
        .style(
            Style::new()
                .align(AlignItems::CENTER)
                .min_width(Length::Pct(0.0)),
        )
        .child(
            Container::new()
                .style(Style::new().flex_shrink(0.0))
                .child(IconSize::Md.glyph(
                    AssetId::TABLER_MESSAGE_CIRCLE,
                    theme.colors.text_muted.to_reference_paint(),
                ))
                .build(),
        )
        .child(
            TextRole::Label
                .text(theme, title.to_owned())
                .overflow(aqua_text::overflow::OverflowMode::EndEllipsis)
                .style(Style::new().min_width(Length::Pct(0.0)).flex_shrink(1.0))
                .build(),
        )
        .build();
    Surface::Tooltip(Tooltip::Brief)
        .build(theme, vec![content])
        .style(Style::new().max_width(Length::Px(DRAG_PREVIEW_WIDTH)))
        .with_key("sidebar-thread-drag")
}
