use super::{
    ArtisanTheme, Duration, Element, Frame, MediaServices, Playback, Rc, Transport, Video, Volume,
};
use crate::ui::{
    kit::{
        Button, ButtonSize, ButtonTone, Finish, IconButton, IconButtonSize, IconSize,
        Media as MediaKind, Space, Spaced, Surface, TextRole, Underlay, concentric,
    },
    media::preview::{Effect, OpenPreview, Subject},
    theme::{Oklch, Opacity, ThemeMode},
};
use aqua_core::{
    BackgroundPaint, BackgroundStop, CornerRadii, CursorIcon, DisplayItem, GradientColorSpace,
    InputEvent, Key, NamedKey, NumericRangeSemantics, PointerButton, Rect, Role,
};
use aqua_ui::{
    element::{Canvas, Container, Media, ui},
    input::{CaptureRequest, EventPhase, FocusRequest, InputKind, InputResponse, RoutedInput},
    style::{Length, Style},
};
use editor_assets::AssetId;

const FRAME: Surface = Surface::Media(MediaKind::Frame);

const INSET: f32 = Space::S8.px();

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

fn gradient(angle: f32, [from, to]: [Oklch; 2]) -> BackgroundPaint {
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

fn progress(theme: &ArtisanTheme, bounds: Rect, share: f32) -> Vec<DisplayItem> {
    let y = bounds.y + bounds.h / 2.0;
    let played = bounds.w * share;
    let rail = |w, background| DisplayItem::BackgroundPaint {
        bounds: Rect {
            x: bounds.x,
            y: y - 2.0,
            w,
            h: 4.0,
        },
        corners: CornerRadii::uniform(2.0),
        background,
    };
    let white = theme.colors.white;
    vec![
        rail(
            bounds.w,
            BackgroundPaint::Solid(white.at(Opacity::ProgressTrack).to_reference_paint()),
        ),
        rail(played, gradient(90.0, theme.colors.link_gradient)),
        DisplayItem::BackgroundPaint {
            bounds: Rect {
                x: bounds.x + played - 5.0,
                y: y - 5.0,
                w: 10.0,
                h: 10.0,
            },
            corners: CornerRadii::uniform(5.0),
            background: BackgroundPaint::Solid(white.to_reference_paint()),
        },
    ]
}

fn shade(theme: &ArtisanTheme, height: f32) -> Element {
    let black = theme.colors.black;
    Container::new()
        .height((height - 2.0).clamp(0.0, 120.0))
        .radius(concentric(FRAME.radius_px(), 1.0))
        .style(
            Style::new()
                .absolute_at(Some(1.0), None, Some(1.0), Some(1.0))
                .background_paint(gradient(
                    180.0,
                    [black.at(Opacity::Clear), black.at(Opacity::Backdrop)],
                )),
        )
        .build()
        .exclude_from_hit_testing()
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

    fn set_volume(&self, volume: Volume) {
        volume.apply();
        let active = self.active.borrow().upgrade();
        if let Some(session) = active {
            session.borrow().audio.set_volume(volume.percent());
        }
        (self.invalidate)();
    }

    fn volume(&self, theme: &ArtisanTheme, width: f32) -> Element {
        let palette = *theme;
        let level = Volume::current().percent();
        let keyboard = self.clone();
        let mut slider = Canvas::new()
            .style(
                Style::new()
                    .width(Length::Px(width))
                    .height(Length::Px(Space::S24.px())),
            )
            .on_paint(move |bounds| progress(&palette, bounds, f32::from(level) / 100.0))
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
            .focusable(true)
            .on_input(InputKind::KeyDown, EventPhase::Bubble, move |event| {
                let RoutedInput::Native(InputEvent::KeyDown(key)) = &event.input else {
                    return InputResponse::default();
                };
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
                keyboard.set_volume(next);
                next.save();
                InputResponse {
                    stop_propagation: true,
                    ..InputResponse::handled()
                }
            });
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
                let (x, capture) =
                    if let InputEvent::PointerDown(pointer, PointerButton::Primary) = input {
                        (pointer.position.x, CaptureRequest::Capture)
                    } else if let InputEvent::PointerMove(pointer) = input
                        && origin.is_some()
                    {
                        (pointer.position.x, CaptureRequest::None)
                    } else if let InputEvent::PointerUp(pointer, PointerButton::Primary) = input
                        && origin.is_some()
                    {
                        (pointer.position.x, CaptureRequest::Release)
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
                let share = ((x - event.bounds.x) / event.bounds.w.max(1.0)).clamp(0.0, 1.0);
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "rounded percentage is in 0..=100"
                )]
                let percent = (share * 100.0).round() as u8;
                let next = initial.at(percent);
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

    fn button(
        &self,
        theme: &ArtisanTheme,
        id: &str,
        label: &str,
        icon: AssetId,
        finish: Finish,
        activate: Rc<dyn Fn()>,
    ) -> Element {
        IconButton::new(
            format!("{}-{id}", self.key),
            *theme,
            icon,
            format!("{label} {}", self.name),
            IconButtonSize::Lg,
            finish,
        )
        .on_activate(move |_| activate())
        .build_with_glyph(IconSize::Lg.glyph(icon, theme.colors.text.to_reference_paint()))
    }

    fn expand_button(
        &self,
        theme: &ArtisanTheme,
        expanded: bool,
        poster: bool,
        resize: Rc<dyn Fn()>,
    ) -> Element {
        self.button(
            theme,
            "expand",
            if expanded { "Collapse" } else { "Expand" },
            if expanded {
                AssetId::ARTISAN_VIDEO_SHRINK
            } else {
                AssetId::ARTISAN_VIDEO_EXPAND
            },
            if poster {
                Finish::Floating(Underlay::Inset)
            } else {
                Finish::Plain
            },
            resize,
        )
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
            .radius(FRAME.radius_px())
            .clip(true)
            .style(
                centered()
                    .flex_shrink(0.0)
                    .background_paint(BackgroundPaint::Solid(
                        theme.colors.surface.to_reference_paint(),
                    )),
            );
        let video = self.clone();
        let toggle: Rc<dyn Fn()> = Rc::new(move || video.toggle());
        match &session.playback {
            Playback::Loading(_) => stage
                .child(
                    TextRole::Label
                        .text(theme, "Loading video…")
                        .hsl_color(theme.colors.text.to_reference_text_color())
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
                        .radius(FRAME.radius_px())
                        .border((1.0, theme.colors.line.to_paint()))
                        .child(
                            Media::new(frame.image.clone())
                                .style(
                                    Style::new()
                                        .radius(Length::Px(concentric(FRAME.radius_px(), 1.0))),
                                )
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
                let overlay = ArtisanTheme {
                    typography: theme.typography,
                    ..*ArtisanTheme::for_mode_and_contrast(ThemeMode::Dark, theme.colors.contrast)
                };
                let theme = &overlay;
                let expand = self.expand_button(theme, expanded, poster, resize);
                if poster {
                    self.poster(stage, theme, frame, expand, toggle, action)
                } else {
                    stage
                        .child(shade(theme, height))
                        .child(self.controls(theme, width, frame, expand))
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
        let play = AssetId::TABLER_PLAYER_PLAY_FILLED;
        let face = Surface::Pill(
            2.0_f32.mul_add(Surface::Pill(0.0).padding_px(), IconButtonSize::Lg.edge()),
        );
        let button = IconButton::new(
            format!("{}-play", self.key),
            *theme,
            play,
            format!("{action} {}", self.name),
            IconButtonSize::Lg,
            Finish::Plain,
        )
        .within(face)
        .on_activate(move |_| toggle())
        .build_with_glyph(IconSize::Lg.glyph(play, theme.colors.text.to_reference_paint()));
        stage = stage.child(face.build(theme, vec![button])).child(
            Container::new()
                .style(Style::new().absolute_at(None, None, Some(INSET), Some(INSET)))
                .child(expand)
                .build(),
        );
        if let Some(duration) = frame.clip.duration {
            let height = 2.0_f32.mul_add(
                Surface::Pill(0.0).padding_px(),
                TextRole::Caption.line_px(theme),
            );
            let stamp = TextRole::Caption
                .text(theme, length(duration))
                .wrap(false)
                .build();
            stage = stage.child(
                Container::new()
                    .style(Style::new().absolute_at(Some(INSET), None, None, Some(INSET)))
                    .child(Surface::Pill(height).build(theme, vec![stamp]))
                    .build()
                    .exclude_from_hit_testing(),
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
    ) -> Element {
        let playing = matches!(frame.transport, Transport::Playing(_));
        let action = if playing { "Pause" } else { "Play" };
        let video = self.clone();
        let toggle: Rc<dyn Fn()> = Rc::new(move || video.toggle());

        let play = self.button(
            theme,
            "play",
            action,
            if playing {
                AssetId::TABLER_PLAYER_PAUSE_FILLED
            } else {
                AssetId::TABLER_PLAYER_PLAY_FILLED
            },
            Finish::Plain,
            toggle,
        );
        let muted = Volume::current().percent() == 0;
        let video = self.clone();
        let mute = self.button(
            theme,
            "mute",
            if muted { "Unmute" } else { "Mute" },
            if muted {
                AssetId::ARTISAN_VIDEO_MUTE
            } else {
                AssetId::ARTISAN_VIDEO_SOUND
            },
            Finish::Plain,
            Rc::new(move || {
                let next = Volume::current().toggle();
                video.set_volume(next);
                next.save();
            }),
        );
        let mut row = Container::row()
            .width(Length::Pct(100.0))
            .spaced(Space::S8)
            .style(centered())
            .child(play);
        if width >= 260.0 {
            row = row.child(
                TextRole::LabelStrong
                    .text(theme, clock(frame.position.as_secs()))
                    .wrap(false)
                    .build(),
            );
            if width >= 352.0
                && let Some(duration) = frame.clip.duration
            {
                row = row.child(
                    TextRole::Label
                        .text(theme, format!("/  {}", length(duration)))
                        .hsl_color(theme.colors.text_muted.to_reference_text_color())
                        .wrap(false)
                        .build(),
                );
            }
        }
        let mut buttons = row
            .child(Container::new().style(Style::new().flex_grow(1.0)).build())
            .child(mute);
        if width >= 204.0 {
            buttons = buttons.child(self.volume(theme, (width * 0.18).clamp(44.0, 96.0)));
        }
        let buttons = buttons.child(expand).build();
        let inset = Space::S12.px();
        let mut controls = Container::column().style(Style::new().absolute_at(
            Some(inset),
            None,
            Some(inset),
            Some(INSET),
        ));
        if let Some(duration) = frame.clip.duration {
            controls = controls.child(
                Container::row()
                    .width(Length::Pct(100.0))
                    .child(Container::new().width(INSET).build())
                    .child(self.timeline(theme, frame, playing, duration))
                    .child(Container::new().width(INSET).build())
                    .build(),
            );
        }
        controls.child(buttons).build()
    }

    fn timeline(
        &self,
        theme: &ArtisanTheme,
        frame: &Frame,
        playing: bool,
        duration: Duration,
    ) -> Element {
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
        let palette = *theme;
        Canvas::new()
            .style(
                Style::new()
                    .height(Length::Px(Space::S20.px()))
                    .flex_grow(1.0),
            )
            .on_paint(move |bounds| progress(&palette, bounds, share))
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
