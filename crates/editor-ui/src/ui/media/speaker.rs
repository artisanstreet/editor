use super::volume::{Output, Volume};
use crate::ui::{
    asset::svg_glyph,
    carved::{
        Carve,
        face::{Face, Outline},
    },
    kit::{Finish, IconButton, IconButtonSize, Space, Surface},
    motion::MotionDuration,
    progress,
    theme::{ArtisanTheme, Motion, Oklch, Opacity},
};
use aqua_core::{
    BackgroundPaint, BackgroundStop, CornerRadii, CursorIcon, DisplayItem, GradientColorSpace,
    InputEvent, Key, NamedKey, NumericRangeSemantics, PointerButton, Rect, Role,
};
use aqua_ui::{
    element::{Canvas, Container, Element},
    input::{CaptureRequest, EventPhase, FocusRequest, InputKind, InputResponse, RoutedInput},
    style::{Length, Style},
};
use editor_assets::AssetId;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

fn glyph(theme: &ArtisanTheme, level: u8) -> Element {
    let edge = 22.0;
    let mut icon = Container::new().width(edge).height(edge);
    for (index, (path, visible)) in [
        ("M2 9h4l5-4v14l-5-4H2z", true),
        ("M14 10q1.4 2 0 4", level > 0),
        ("M17 7.5q3.2 4.5 0 9", level > 33),
        ("M20 5q5 7 0 14", level > 66),
        ("M15 9.5l5 5m0-5l-5 5", level == 0),
    ]
    .into_iter()
    .enumerate()
    {
        let source = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="{path}"/></svg>"#
        );
        let fade = match theme.interaction.motion {
            Motion::Full => aqua::Motion::tween(
                MotionDuration::Quick.as_duration().as_secs_f64(),
                aqua::Easing::EaseOut,
            ),
            Motion::Reduced => aqua::Motion::INSTANT,
        };
        let layer = Container::new()
            .style(Style::new().absolute_at(Some(0.0), Some(0.0), None, None))
            .opacity(if visible { 1.0 } else { 0.0 })
            .animate(aqua::motion::Animate::new().opacity(fade))
            .child(svg_glyph(
                source.into(),
                edge,
                Some(theme.colors.text.to_reference_paint()),
            ))
            .build()
            .with_key(format!("wave-{index}"));
        icon = icon.child(layer);
    }
    icon.build().exclude_from_hit_testing()
}

#[derive(Clone, Default)]
pub(crate) struct SpeakerState {
    anchor: Rc<RefCell<Option<String>>>,
    drag: Rc<Cell<Option<Volume>>>,
}

impl SpeakerState {
    pub(crate) fn close(&self) {
        self.anchor.borrow_mut().take();
    }
}

#[derive(Clone)]
pub(crate) struct Speaker {
    pub(crate) key: String,
    pub(crate) name: String,
    pub(crate) state: SpeakerState,
    pub(crate) output: Output,
    pub(crate) invalidate: Rc<dyn Fn()>,
    pub(crate) adjust: Rc<dyn Fn(u8)>,
}

impl Speaker {
    pub(crate) const RAIL: f32 = 88.0;

    fn open(&self) -> bool {
        self.state.anchor.borrow().as_deref() == Some(&self.key)
    }

    fn show_volume(&self, open: bool) {
        if self.open() == open {
            return;
        }
        *self.state.anchor.borrow_mut() = open.then(|| self.key.clone());
        (self.invalidate)();
    }

    pub(crate) fn view(&self, theme: &ArtisanTheme, rail: f32) -> Element {
        let level = self.output.current().percent();
        let action = if level == 0 { "Unmute" } else { "Mute" };
        let click = self.clone();
        let button = IconButton::new(
            format!("{}-mute", self.key),
            *theme,
            AssetId::ARTISAN_VIDEO_SOUND,
            format!("{action} {}", self.name),
            IconButtonSize::Lg,
            Finish::Plain,
        )
        .on_activate(move |event| {
            if matches!(
                event.source,
                Some(aqua_ui::tree::ActivationSource::Touch { .. })
            ) {
                click.show_volume(!click.open());
                return;
            }
            let next = click.output.current().toggle();
            click.set_volume(next);
            click.output.save(next);
        })
        .build_with_glyph(glyph(theme, level));
        let edge = IconButtonSize::Lg.edge();
        let mut anchor = Container::new().width(edge).height(edge).child(button);
        if self.open() || self.state.drag.get().is_some() {
            let content = Container::column()
                .style(
                    Style::new()
                        .align(aqua_ui::AlignItems::CENTER)
                        .justify(aqua_ui::JustifyContent::CENTER)
                        .flex_grow(1.0),
                )
                .child(self.volume(theme, rail))
                .build();
            let pill = Surface::Pill(edge)
                .build(theme, vec![content])
                .style(Style::new().height(Length::Px(rail + 32.0)));
            anchor = anchor.child(
                Container::column()
                    .width(edge)
                    .style(Style::new().absolute_at(Some(0.0), None, None, Some(edge)))
                    .child(pill)
                    .child(Container::new().height(Space::S24.px()).build())
                    .build(),
            );
        }
        let hover = self.clone();
        let held = self.clone();
        let keyboard = self.clone();
        anchor
            .build()
            .with_key(format!("{}-speaker", self.key))
            .on_hover_change(move |inside| hover.show_volume(inside))
            .on_input(InputKind::PointerDown, EventPhase::Capture, move |event| {
                if matches!(
                    event.input,
                    RoutedInput::Native(InputEvent::PointerDown(_, PointerButton::Secondary))
                ) {
                    let next = held.output.current().toggle();
                    held.set_volume(next);
                    held.output.save(next);
                    return InputResponse::handled();
                }
                InputResponse::default()
            })
            .on_input(InputKind::KeyDown, EventPhase::Bubble, move |event| {
                let RoutedInput::Native(InputEvent::KeyDown(key)) = &event.input else {
                    return InputResponse::default();
                };
                if key.key == Key::Named(NamedKey::Escape) && keyboard.open() {
                    keyboard.show_volume(false);
                    return InputResponse {
                        stop_propagation: true,
                        ..InputResponse::handled()
                    };
                }
                let volume = keyboard.output.current();
                let percent = match key.key {
                    Key::Named(NamedKey::Left | NamedKey::Down) => {
                        volume.percent().saturating_sub(5)
                    }
                    Key::Named(NamedKey::Right | NamedKey::Up) => volume.percent() + 5,
                    Key::Named(NamedKey::Home) => 0,
                    Key::Named(NamedKey::End) => 100,
                    Key::Char(_) | Key::Named(_) => return InputResponse::default(),
                };
                let next = volume.at(percent);
                keyboard.show_volume(true);
                keyboard.set_volume(next);
                keyboard.output.save(next);
                InputResponse {
                    stop_propagation: true,
                    ..InputResponse::handled()
                }
            })
    }

    fn set_volume(&self, volume: Volume) {
        self.output.apply(volume);
        (self.adjust)(volume.percent());
        (self.invalidate)();
    }

    fn volume(&self, theme: &ArtisanTheme, height: f32) -> Element {
        let level = self.output.current().percent();
        let reach = Space::S32.px();
        let mut slider = volume_track(theme, f32::from(level) / 100.0, reach)
            .width(reach)
            .height(height)
            .build()
            .with_key(format!("{}-volume", self.key))
            .cursor(CursorIcon::Pointer)
            .role(Role::Slider)
            .debug_selector(crate::ui::touch::VOLUME_RAIL)
            .aria_label(format!("Volume for {}", self.name))
            .aria_range(NumericRangeSemantics {
                min: 0.0,
                max: 100.0,
                value: f64::from(level),
                step: 5.0,
            })
            .focusable(true);
        for kind in [
            InputKind::PointerDown,
            InputKind::PointerMove,
            InputKind::PointerUp,
            InputKind::PointerCancel,
        ] {
            let speaker = self.clone();
            slider = slider.on_input(kind, EventPhase::Bubble, move |event| {
                let RoutedInput::Native(input) = &event.input else {
                    return InputResponse::default();
                };
                let origin = speaker.state.drag.get();
                let (y, capture) =
                    if let InputEvent::PointerDown(pointer, PointerButton::Primary) = input {
                        (pointer.position.y, CaptureRequest::Capture)
                    } else if let InputEvent::PointerMove(pointer) = input
                        && origin.is_some()
                    {
                        (pointer.position.y, CaptureRequest::None)
                    } else if let InputEvent::PointerUp(pointer, PointerButton::Primary) = input
                        && origin.is_some()
                    {
                        (pointer.position.y, CaptureRequest::Release)
                    } else if let InputEvent::PointerCancel { .. } = input
                        && let Some(level) = origin
                    {
                        speaker.state.drag.set(None);
                        speaker.set_volume(level);
                        return InputResponse::handled();
                    } else {
                        return InputResponse::default();
                    };
                let initial = origin.unwrap_or_else(|| speaker.output.current());
                speaker
                    .state
                    .drag
                    .set((capture != CaptureRequest::Release).then_some(initial));
                let next = initial.at_height(y - event.bounds.y, event.bounds.h);
                speaker.set_volume(next);
                if capture == CaptureRequest::Release {
                    speaker.output.save(next);
                }
                InputResponse {
                    pointer_capture: capture,
                    focus: FocusRequest::Focus,
                    stop_propagation: true,
                    ..InputResponse::handled()
                }
            });
        }
        slider
    }
}

pub(super) fn gradient(angle: f32, [from, to]: [Oklch; 2]) -> BackgroundPaint {
    BackgroundPaint::LinearGradient {
        angle,
        color_space: GradientColorSpace::Oklab,
        stops: [
            BackgroundStop {
                percentage: 0.0,
                color: from.to_reference_paint(),
            },
            BackgroundStop {
                percentage: 1.0,
                color: to.to_reference_paint(),
            },
        ],
    }
}

const VOLUME_FILL: f32 = 4.0;

fn volume_track(theme: &ArtisanTheme, share: f32, reach: f32) -> Container {
    let palette = *theme;
    let thickness = 2.0_f32.mul_add(progress::INSET, VOLUME_FILL);
    let edge = (reach - thickness) / 2.0;
    let end = Some(-progress::INSET);
    let well = progress::track_style(&Carve::of(theme), theme.colors.black, thickness)
        .absolute_at(Some(edge), end, None, end)
        .width(Length::Px(thickness));
    Container::new()
        .child(
            Container::new()
                .style(well)
                .build()
                .exclude_from_hit_testing(),
        )
        .child(
            Canvas::new()
                .style(Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
                .on_paint(move |bounds| paint_volume(&palette, bounds, share))
                .build()
                .exclude_from_hit_testing(),
        )
}

fn paint_volume(theme: &ArtisanTheme, bounds: Rect, share: f32) -> Vec<DisplayItem> {
    let x = bounds.center().x;
    let h = bounds.h * share;
    let top = bounds.bottom() - h;
    let thumb = Rect {
        x: x - 8.0,
        y: top - 8.0,
        w: 16.0,
        h: 16.0,
    };
    let radius = 5.0;
    let mut items = vec![
        DisplayItem::BackgroundPaint {
            bounds: Rect {
                x: x - VOLUME_FILL / 2.0,
                y: top,
                w: VOLUME_FILL,
                h,
            },
            corners: CornerRadii::uniform(VOLUME_FILL / 2.0),
            background: gradient(0.0, theme.colors.link_gradient),
        },
        Face::pill(radius).item(thumb),
    ];
    items.extend(
        Outline::of(theme)
            .with_rim(theme.colors.link_gradient[1].at(Opacity::ToneIcon))
            .item(thumb, radius),
    );
    items
}
