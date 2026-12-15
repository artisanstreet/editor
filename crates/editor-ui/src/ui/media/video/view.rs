use super::{ArtisanTheme, Element, Frame, MediaServices, Playback, Rc, Transport, Video};
use crate::ui::{
    carved::{
        Carve,
        face::{Face, Outline},
    },
    kit::{
        Button, ButtonSize, ButtonTone, Finish, IconButton, IconButtonSize, IconSize,
        Media as MediaKind, Space, Spaced, Surface, TextRole, Underlay, concentric,
    },
    media::{
        preview::{Effect, OpenPreview, Subject},
        timeline::{Timeline, elapsed, length},
    },
    progress,
    theme::{Oklch, Opacity, ThemeMode},
};
use aqua_core::{
    BackgroundPaint, BackgroundStop, CornerRadii, CursorIcon, DisplayItem, GradientColorSpace,
    Rect, Role,
};
use aqua_ui::{
    element::{Canvas, Container, Media, ui},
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

const VOLUME_FILL: f32 = 4.0;

pub(super) fn volume_track(theme: &ArtisanTheme, share: f32, reach: f32) -> Container {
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
        if !expanded {
            stage = stage.child(session.demand.observe(std::sync::Arc::clone(&session.wake)));
        }
        let video = self.clone();
        let toggle: Rc<dyn Fn()> = Rc::new(move || video.toggle());
        match &session.playback {
            Playback::Dormant(_) | Playback::Loading(..) => stage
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
                let playing = frame.playing();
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
                            Media::new(frame.surface.image())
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
                    interaction: theme.interaction,
                    ..*ArtisanTheme::for_mode_and_contrast(ThemeMode::Dark, theme.colors.contrast)
                };
                let theme = &overlay;
                let expand = self.expand_button(theme, expanded, poster, resize);
                if poster {
                    self.poster(stage, theme, frame, expand, toggle, action)
                } else {
                    stage
                        .child(shade(theme, height))
                        .child(self.controls(theme, width, height, frame, expand))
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
        height: f32,
        frame: &Frame,
        expand: Element,
    ) -> Element {
        let playing = frame.playing();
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
        let mut row = Container::row()
            .width(Length::Pct(100.0))
            .spaced(Space::S8)
            .style(centered())
            .child(play);
        if width >= 184.0 {
            row = row.child(
                TextRole::LabelStrong
                    .text(theme, elapsed(frame.position(), frame.clip.duration))
                    .wrap(false)
                    .build(),
            );
            if width >= 240.0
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
        let buttons = row
            .child(Container::new().style(Style::new().flex_grow(1.0)).build())
            .child(self.speaker(theme, height))
            .child(expand)
            .build();
        let inset = Space::S12.px();
        let mut controls = Container::column().style(Style::new().absolute_at(
            Some(inset),
            None,
            Some(inset),
            Some(INSET),
        ));
        if let Some(duration) = frame.clip.duration {
            let session = Rc::clone(&self.session);
            let video = self.clone();
            let timeline = Timeline {
                position: frame.position(),
                duration,
                playing,
            };
            controls = controls.child(
                Container::row()
                    .width(Length::Pct(100.0))
                    .child(timeline.view(
                        theme,
                        format!("{}-timeline", self.key),
                        &self.name,
                        move || session.borrow().drag(),
                        move |seek| {
                            video.session.borrow_mut().scrub(seek);
                            (video.invalidate)();
                        },
                    ))
                    .build(),
            );
        }
        controls.child(buttons).build()
    }
}
