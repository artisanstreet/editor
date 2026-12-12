use super::{
    ArtisanTheme, Duration, Element, Frame, MediaServices, Playback, Rc, Session, Transport, Video,
};
use crate::ui::{
    kit::{Button, ButtonSize, ButtonTone, TextRole},
    media::preview::{Effect, OpenPreview, Subject},
    theme::Oklch,
};
use aqua_core::{
    BackgroundPaint, CursorIcon, InputEvent, Key, NamedKey, NumericRangeSemantics, PointerButton,
    Role,
};
use aqua_ui::{
    element::{Container, Media, ui},
    input::{CaptureRequest, EventPhase, InputKind, InputResponse, RoutedInput},
    style::{Length, Style},
};
use editor_assets::AssetId;

const WHITE: Oklch = Oklch::new(1.0, 0.0, 0.0);
fn dark(alpha: f32) -> BackgroundPaint {
    BackgroundPaint::Solid(
        Oklch::new(0.12, 0.01, 265.0)
            .with_alpha(alpha)
            .to_reference_paint(),
    )
}
fn centered() -> Style {
    Style::new()
        .align(aqua_ui::AlignItems::CENTER)
        .justify(aqua_ui::JustifyContent::CENTER)
}
fn length(time: Duration) -> String {
    clock(
        time.as_secs()
            .saturating_add(u64::from(time.subsec_nanos() != 0)),
    )
}

fn clock(seconds: u64) -> String {
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

impl Video {
    pub(in crate::ui::media) fn refresh(&self) -> bool {
        let changed = self.session.borrow_mut().drain();
        if changed {
            (self.invalidate)();
        }
        changed
    }

    pub(super) fn inline(&self, theme: &ArtisanTheme, media: &MediaServices) -> Element {
        let aspect = self.aspect();
        let width = media.width.min(720.0).min(480.0 * aspect).max(1.0);
        let video = self.clone();
        let effect = Rc::clone(&media.effect);
        let fetcher = media.fetcher.clone();
        self.view(
            theme,
            width,
            width / aspect,
            false,
            Rc::new(move || {
                effect(Effect::Open(OpenPreview {
                    fetcher: fetcher.clone(),
                    subject: Subject::Video(video.clone()),
                    opener_key: format!("{}-expand", video.key),
                }));
            }),
        )
    }

    pub(in crate::ui::media) fn expanded(
        &self,
        theme: &ArtisanTheme,
        width: f32,
        height: f32,
        collapse: Rc<dyn Fn()>,
    ) -> Element {
        let mut full = self.clone();
        full.key = format!("{}-preview", self.key);
        full.view(theme, width, height, true, collapse)
    }

    fn action(&self, apply: impl Fn(&mut Session) + 'static) -> Rc<dyn Fn()> {
        let session = Rc::clone(&self.session);
        let invalidate = Rc::clone(&self.invalidate);
        Rc::new(move || {
            apply(&mut session.borrow_mut());
            invalidate();
        })
    }

    fn button(
        &self,
        id: &str,
        label: &str,
        icon: AssetId,
        size: f32,
        activate: Rc<dyn Fn()>,
    ) -> Element {
        let prominent = size > 40.0;
        ui::Button::builder()
            .style(
                centered()
                    .width(Length::Px(size))
                    .height(Length::Px(size))
                    .flex_shrink(0.0)
                    .background_paint(dark(if prominent { 0.68 } else { 0.0 })),
            )
            .radius(size / 2.0)
            .border((
                1.0,
                WHITE
                    .with_alpha(if prominent { 0.27 } else { 0.0 })
                    .to_paint(),
            ))
            .child((self.glyph)(
                icon,
                if prominent { 30.0 } else { 19.0 },
                WHITE.to_reference_paint(),
            ))
            .on_activate(move || activate())
            .build()
            .with_key(format!("{}-{id}", self.key))
            .role(Role::Button)
            .aria_label(format!("{label} {}", self.name))
            .keyboard_activation()
            .focusable(true)
            .cursor(CursorIcon::Pointer)
    }

    fn view(
        &self,
        theme: &ArtisanTheme,
        width: f32,
        height: f32,
        expanded: bool,
        resize: Rc<dyn Fn()>,
    ) -> Element {
        let session = self.session.borrow();
        let mut stage = Container::new()
            .width(width)
            .height(height)
            .radius(12.0)
            .clip(true)
            .style(centered().flex_shrink(0.0).background_paint(dark(1.0)));
        let video = self.clone();
        let toggle: Rc<dyn Fn()> = Rc::new(move || video.toggle());
        match &session.playback {
            Playback::Loading(_) => stage
                .child(
                    TextRole::Label
                        .text(theme, "Loading video…")
                        .hsl_color(WHITE.to_reference_text_color())
                        .build(),
                )
                .build(),
            Playback::Consent | Playback::Failed(_) => {
                let label = if let Playback::Failed(message) = &session.playback {
                    format!("{message} · Retry")
                } else {
                    "Load remote video".to_owned()
                };
                stage
                    .child(
                        Button::text(self.key.clone(), *theme, ButtonTone::Neutral, label)
                            .size(ButtonSize::Sm)
                            .on_activate(move |_| toggle())
                            .build(),
                    )
                    .build()
            }
            Playback::Ready(frame) => {
                let playing = matches!(frame.transport, Transport::Playing(_));
                let poster = matches!(frame.transport, Transport::Poster | Transport::Ended);
                let action = if playing {
                    "Pause"
                } else if matches!(frame.transport, Transport::Ended) {
                    "Replay"
                } else {
                    "Play"
                };
                let surface = Rc::clone(&toggle);
                stage = stage.child(
                    ui::Button::builder()
                        .style(
                            centered()
                                .absolute_at(Some(0.0), Some(0.0), None, None)
                                .width(Length::Px(width))
                                .height(Length::Px(height)),
                        )
                        .radius(12.0)
                        .border((1.0, WHITE.with_alpha(0.15).to_paint()))
                        .child(
                            Media::new(frame.image.clone())
                                .style(Style::new().radius(Length::Px(11.0)))
                                .width((width - 2.0).max(1.0))
                                .height((height - 2.0).max(1.0))
                                .build(),
                        )
                        .on_activate(move || surface())
                        .build()
                        .with_key(format!("{}-surface", self.key))
                        .role(Role::Button)
                        .aria_label(format!("{action} {}", self.name))
                        .keyboard_activation()
                        .focusable(true)
                        .cursor(CursorIcon::Pointer),
                );
                let expand = self.button(
                    "expand",
                    if expanded { "Collapse" } else { "Expand" },
                    if expanded {
                        AssetId::ARTISAN_VIDEO_SHRINK
                    } else {
                        AssetId::ARTISAN_VIDEO_EXPAND
                    },
                    32.0,
                    resize,
                );
                if poster {
                    self.poster(stage, theme, frame, expand, toggle, action)
                } else {
                    stage
                        .child(self.controls(theme, width, frame, expand, session.muted))
                        .build()
                }
            }
        }
    }

    fn poster(
        &self,
        mut stage: Container,
        theme: &ArtisanTheme,
        frame: &Frame,
        expand: Element,
        toggle: Rc<dyn Fn()>,
        action: &str,
    ) -> Element {
        stage = stage
            .child(self.button(
                "play",
                action,
                AssetId::TABLER_PLAYER_PLAY_FILLED,
                60.0,
                toggle,
            ))
            .child(
                Container::new()
                    .style(
                        Style::new()
                            .absolute_at(None, None, Some(10.0), Some(10.0))
                            .background_paint(dark(0.68)),
                    )
                    .radius(10.0)
                    .border((1.0, WHITE.with_alpha(0.16).to_paint()))
                    .child(expand)
                    .build(),
            );
        if let Some(duration) = frame.clip.duration {
            stage = stage.child(
                Container::new()
                    .style(
                        centered()
                            .absolute_at(Some(10.0), None, None, Some(10.0))
                            .background_paint(dark(0.68)),
                    )
                    .width(56.0)
                    .height(26.0)
                    .radius(8.0)
                    .border((1.0, WHITE.with_alpha(0.16).to_paint()))
                    .child(
                        TextRole::Caption
                            .text(theme, length(duration))
                            .hsl_color(WHITE.to_reference_text_color())
                            .build(),
                    )
                    .build(),
            );
        }

        stage.build()
    }

    fn controls(
        &self,
        theme: &ArtisanTheme,
        width: f32,
        frame: &Frame,
        expand: Element,
        muted: bool,
    ) -> Element {
        let playing = matches!(frame.transport, Transport::Playing(_));
        let action = if playing { "Pause" } else { "Play" };
        let video = self.clone();
        let toggle: Rc<dyn Fn()> = Rc::new(move || video.toggle());

        let play = self.button(
            "play",
            action,
            if playing {
                AssetId::TABLER_PLAYER_PAUSE_FILLED
            } else {
                AssetId::TABLER_PLAYER_PLAY_FILLED
            },
            32.0,
            toggle,
        );
        let mute = self.button(
            "mute",
            if muted { "Unmute" } else { "Mute" },
            if muted {
                AssetId::ARTISAN_VIDEO_MUTE
            } else {
                AssetId::ARTISAN_VIDEO_SOUND
            },
            32.0,
            self.action(|s| {
                s.muted = !s.muted;
                s.sync_audio();
            }),
        );
        let mut controls = Container::row()
            .height(38.0)
            .radius(11.0)
            .border((1.0, WHITE.with_alpha(0.14).to_paint()))
            .style(
                centered()
                    .absolute_at(Some(8.0), None, Some(8.0), Some(8.0))
                    .gap(4.0)
                    .background_paint(dark(0.78)),
            )
            .child(play);
        if width > 280.0 {
            let time = frame.clip.duration.map_or_else(
                || clock(frame.position.as_secs()),
                |duration| format!("{} / {}", clock(frame.position.as_secs()), length(duration)),
            );
            controls = controls.child(
                TextRole::Caption
                    .text(theme, time)
                    .hsl_color(WHITE.to_reference_text_color())
                    .build(),
            );
        }
        controls
            .child(self.timeline(frame, playing))
            .child(mute)
            .child(expand)
            .build()
    }

    fn timeline(&self, frame: &Frame, playing: bool) -> Element {
        let Some(duration) = frame.clip.duration else {
            return Container::new().style(Style::new().flex_grow(1.0)).build();
        };
        let share = (frame.position.as_secs_f32() / duration.as_secs_f32()).clamp(0.0, 1.0);
        let session = Rc::clone(&self.session);
        let invalidate = Rc::clone(&self.invalidate);
        let position = frame.position;
        let seek = Rc::new(move |target: Duration| {
            let target = target.min(duration.saturating_sub(Duration::from_millis(100)));
            session.borrow_mut().seek(target, playing);
            invalidate();
        });
        let keyboard = Rc::clone(&seek);
        let step = Duration::from_secs(5);
        Container::new()
            .height(30.0)
            .style(centered().flex_grow(1.0))
            .child(
                Container::new()
                    .width(Length::Pct(100.0))
                    .height(5.0)
                    .radius(2.5)
                    .style(Style::new().background_paint(BackgroundPaint::Solid(
                        WHITE.with_alpha(0.35).to_reference_paint(),
                    )))
                    .child(
                        Container::new()
                            .width(Length::Pct(share * 100.0))
                            .height(5.0)
                            .radius(2.5)
                            .style(Style::new().background_paint(BackgroundPaint::Solid(
                                Oklch::new(0.76, 0.13, 250.0).to_reference_paint(),
                            )))
                            .build(),
                    )
                    .build(),
            )
            .build()
            .with_key(format!("{}-timeline", self.key))
            .cursor(CursorIcon::Pointer)
            .role(Role::Slider)
            .aria_label(format!("Seek {}", self.name))
            .aria_range(NumericRangeSemantics {
                min: 0.0,
                max: duration.as_secs_f64(),
                value: position.as_secs_f64(),
                step: step.as_secs_f64(),
            })
            .focusable(true)
            .on_input(InputKind::KeyDown, EventPhase::Bubble, move |event| {
                let RoutedInput::Native(InputEvent::KeyDown(key)) = &event.input else {
                    return InputResponse::default();
                };
                let target = match key.key {
                    Key::Named(NamedKey::Left | NamedKey::Down) => position.saturating_sub(step),
                    Key::Named(NamedKey::Right | NamedKey::Up) => position.saturating_add(step),
                    Key::Named(NamedKey::Home) => Duration::ZERO,
                    Key::Named(NamedKey::End) => duration,
                    Key::Char(_) | Key::Named(_) => return InputResponse::default(),
                };
                keyboard(target);
                InputResponse {
                    stop_propagation: true,
                    ..InputResponse::handled()
                }
            })
            .on_input(InputKind::PointerDown, EventPhase::Bubble, move |event| {
                if matches!(
                    &event.input,
                    RoutedInput::Native(InputEvent::PointerDown(_, PointerButton::Primary))
                ) {
                    return InputResponse {
                        pointer_capture: CaptureRequest::Capture,
                        stop_propagation: true,
                        ..InputResponse::default()
                    };
                }
                InputResponse::default()
            })
            .on_input(InputKind::PointerUp, EventPhase::Bubble, move |event| {
                if let RoutedInput::Native(InputEvent::PointerUp(pointer, PointerButton::Primary)) =
                    &event.input
                {
                    let fraction = ((pointer.position.x - event.bounds.x)
                        / event.bounds.w.max(1.0))
                    .clamp(0.0, 1.0);
                    seek(duration.mul_f32(fraction));
                    return InputResponse {
                        pointer_capture: CaptureRequest::Release,
                        stop_propagation: true,
                        ..InputResponse::default()
                    };
                }
                InputResponse::default()
            })
    }
}
