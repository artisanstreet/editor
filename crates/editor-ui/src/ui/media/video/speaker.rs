use super::{ArtisanTheme, Element, Video, Volume, view::gradient};
use crate::ui::{
    asset::svg_glyph,
    kit::{Finish, IconButton, IconButtonSize, Space, Spaced, Surface, TextRole},
    motion::MotionDuration,
    theme::{Motion, Opacity},
};
use aqua_core::{
    BackgroundPaint, CornerRadii, CursorIcon, DisplayItem, InputEvent, Key, NamedKey,
    NumericRangeSemantics, PointerButton, Rect, Role,
};
use aqua_ui::{
    element::{Canvas, Container},
    input::{CaptureRequest, EventPhase, FocusRequest, InputKind, InputResponse, RoutedInput},
    style::{Length, Style},
};
use editor_assets::AssetId;

fn track(theme: &ArtisanTheme, bounds: Rect, level: u8) -> Vec<DisplayItem> {
    let x = bounds.x + bounds.w / 2.0;
    let bottom = bounds.y + bounds.h;
    let played = bounds.h * f32::from(level) / 100.0;
    let rail = |h, background| DisplayItem::BackgroundPaint {
        bounds: Rect {
            x: x - 2.0,
            y: bottom - h,
            w: 4.0,
            h,
        },
        corners: CornerRadii::uniform(2.0),
        background,
    };
    let white = theme.colors.white;
    vec![
        rail(
            bounds.h,
            BackgroundPaint::Solid(white.at(Opacity::ProgressTrack).to_reference_paint()),
        ),
        rail(played, gradient(0.0, theme.colors.link_gradient)),
        DisplayItem::BackgroundPaint {
            bounds: Rect {
                x: x - 5.0,
                y: bottom - played - 5.0,
                w: 10.0,
                h: 10.0,
            },
            corners: CornerRadii::uniform(5.0),
            background: BackgroundPaint::Solid(white.to_reference_paint()),
        },
    ]
}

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

impl Video {
    fn show_volume(&self, open: bool) {
        let mut session = self.session.borrow_mut();
        if (session.volume_anchor.as_deref() == Some(&self.key)) == open {
            return;
        }
        session.volume_anchor = open.then(|| self.key.clone());
        drop(session);
        (self.invalidate)();
    }

    pub(super) fn speaker(&self, theme: &ArtisanTheme, height: f32) -> Element {
        let level = Volume::current().percent();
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
        .on_activate(move |_| {
            let next = Volume::current().toggle();
            click.set_volume(next);
            next.save();
        })
        .build_with_glyph(glyph(theme, level));
        let edge = IconButtonSize::Lg.edge();
        let mut anchor = Container::new().width(edge).height(edge).child(button);
        let session = self.session.borrow();
        if session.volume_anchor.as_deref() == Some(&self.key) || session.volume_drag.is_some() {
            let rail = (height - 136.0).clamp(24.0, 88.0);
            let label = TextRole::Caption
                .text(theme, format!("{level}%"))
                .wrap(false)
                .build();
            let content = Container::column()
                .style(
                    Style::new()
                        .align(aqua_ui::AlignItems::CENTER)
                        .justify(aqua_ui::JustifyContent::CENTER)
                        .flex_grow(1.0),
                )
                .spaced(Space::S12)
                .child(label)
                .child(self.volume(theme, rail))
                .build();
            let pill = Surface::Pill(48.0)
                .build(theme, vec![content])
                .style(Style::new().height(Length::Px(rail + 56.0)));
            anchor = anchor.child(
                Container::column()
                    .width(48.0)
                    .style(Style::new().absolute_at(Some(-6.0), None, None, Some(edge)))
                    .child(pill)
                    .child(Container::new().height(Space::S24.px()).build())
                    .build(),
            );
        }
        drop(session);
        let hover = self.clone();
        let keyboard = self.clone();
        anchor
            .build()
            .with_key(format!("{}-speaker", self.key))
            .on_hover_change(move |inside| hover.show_volume(inside))
            .on_input(InputKind::KeyDown, EventPhase::Bubble, move |event| {
                let RoutedInput::Native(InputEvent::KeyDown(key)) = &event.input else {
                    return InputResponse::default();
                };
                if key.key == Key::Named(NamedKey::Escape)
                    && keyboard.session.borrow().volume_anchor.as_deref() == Some(&keyboard.key)
                {
                    keyboard.show_volume(false);
                    return InputResponse {
                        stop_propagation: true,
                        ..InputResponse::handled()
                    };
                }
                let volume = Volume::current();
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
                next.save();
                InputResponse {
                    stop_propagation: true,
                    ..InputResponse::handled()
                }
            })
    }

    fn set_volume(&self, volume: Volume) {
        volume.apply();
        let active = self.active.borrow().upgrade();
        if let Some(session) = active {
            session.borrow().audio.set_volume(volume.percent());
        }
        (self.invalidate)();
    }

    fn volume(&self, theme: &ArtisanTheme, height: f32) -> Element {
        let palette = *theme;
        let level = Volume::current().percent();

        let mut slider = Canvas::new()
            .style(
                Style::new()
                    .width(Length::Px(32.0))
                    .height(Length::Px(height)),
            )
            .on_paint(move |bounds| track(&palette, bounds, level))
            .build()
            .with_key(format!("{}-volume", self.key))
            .cursor(CursorIcon::Pointer)
            .role(Role::Slider)
            .aria_label("Video volume")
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
            let video = self.clone();
            slider = slider.on_input(kind, EventPhase::Bubble, move |event| {
                let RoutedInput::Native(input) = &event.input else {
                    return InputResponse::default();
                };
                let origin = video.session.borrow().volume_drag;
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
                        video.session.borrow_mut().volume_drag = None;
                        video.set_volume(level);
                        return InputResponse::handled();
                    } else {
                        return InputResponse::default();
                    };
                let initial = origin.unwrap_or_else(Volume::current);
                video.session.borrow_mut().volume_drag =
                    (capture != CaptureRequest::Release).then_some(initial);
                let next = initial.at_height(y - event.bounds.y, event.bounds.h);
                video.set_volume(next);
                if capture == CaptureRequest::Release {
                    next.save();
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
