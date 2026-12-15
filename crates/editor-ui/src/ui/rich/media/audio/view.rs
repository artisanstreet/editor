use super::{AudioBlock, Track, vinyl};
use crate::ui::carved::face::Outline;
use crate::ui::chrome::card::vertical;
use crate::ui::kit::control::focus_ring;
use crate::ui::kit::{
    Button, ButtonSize, ButtonTone, Finish, IconButton, IconButtonSize, ProblemNotice, Space,
    Spaced, TextRole, Underlay, surface::rimmed,
};
use crate::ui::markdown::presenter::MediaServices;
use crate::ui::media::demand::{ActivePreview, Visibility};
use crate::ui::media::{
    audio::{AudioLoadError, Label, Preview},
    source::{MediaFetcher, MediaLoadError, MediaSource, Parsed},
};
use crate::ui::theme::{ArtisanTheme, Opacity, ThemeMode};
use aqua_core::{
    BackgroundPaint, CornerRadii, DisplayItem, InputEvent, Key, NamedKey, NumericRangeSemantics,
    PointerButton, Rect, Role,
};
use aqua_text::{FontFamily, overflow::OverflowMode};
use aqua_ui::controls::{Control, SliderControl, SliderRange};
use aqua_ui::element::{Element, ui};
use aqua_ui::input::{EventPhase, FocusRequest, InputKind, InputResponse, RoutedInput};
use aqua_ui::style::{Length, Style};
use aqua_ui::tree::{AccessibilityRequest, ActivationSource};
use editor_assets::AssetId;
use editor_audio::{PlaybackState, Snapshot};
use editor_core::{
    Problem,
    runtime::{AbortOnDropHandle, runtime},
};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use std::time::Duration;

const SEEK_STEP: Duration = Duration::from_secs(5);
static NEXT_WAITER: AtomicU64 = AtomicU64::new(1);

struct Row {
    active: ActivePreview,
    waiter: u64,
    path: Option<PathBuf>,
    cue: Cell<Duration>,
    transcript: Cell<Disclosure>,
    timer: RefCell<Option<AbortOnDropHandle<()>>>,
    preview: RefCell<Option<Preview>>,
    rotation: Cell<vinyl::Rotation>,
}

impl Row {
    fn new(path: Option<PathBuf>) -> Self {
        Self {
            active: ActivePreview::default(),
            waiter: NEXT_WAITER.fetch_add(1, Ordering::Relaxed),
            path,
            cue: Cell::new(Duration::ZERO),
            transcript: Cell::new(Disclosure::Closed),
            timer: RefCell::new(None),
            preview: RefCell::new(None),
            rotation: Cell::default(),
        }
    }

    fn tick(&self, live: bool, wake: aqua::mailbox::Wake) {
        let mut timer = self.timer.borrow_mut();
        if live == timer.is_some() {
            return;
        }
        *timer = live.then(|| {
            AbortOnDropHandle::new(runtime().spawn(async move {
                loop {
                    editor_core::runtime::sleep(Duration::from_millis(200))
                        .await
                        .expect("invariant: Editor timers remain available");
                    wake();
                }
            }))
        });
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Disclosure {
    Closed,
    Open,
}
struct State {
    rows: HashMap<(String, usize), Rc<Row>>,
    wake: aqua::mailbox::Mailbox<()>,
}
#[derive(Clone)]
pub(crate) struct AudioState(Rc<RefCell<State>>);
impl Default for AudioState {
    fn default() -> Self {
        Self(Rc::new(RefCell::new(State {
            rows: HashMap::new(),
            wake: aqua::mailbox::Mailbox::new(NonZeroUsize::MIN),
        })))
    }
}
impl AudioState {
    pub(crate) fn bind(&self, ctx: &aqua::AppCtx<'_>, window: aqua::prelude::AquaWindowId) {
        ctx.bind_mailbox(window, &self.0.borrow().wake);
    }
    pub(crate) fn drain(&self) -> bool {
        !self.0.borrow_mut().wake.drain().is_empty()
    }
    pub(crate) fn release(&self, id: &str) {
        self.retain_rows(id, 0);
    }
    fn retain_rows(&self, id: &str, count: usize) {
        self.0
            .borrow_mut()
            .rows
            .retain(|(block, index), _| block != id || *index < count);
    }
    fn row(&self, id: &str, index: usize, path: Option<PathBuf>) -> Rc<Row> {
        let mut state = self.0.borrow_mut();
        let key = (id.to_owned(), index);
        if let Some(row) = state.rows.get(&key)
            && row.path == path
        {
            return Rc::clone(row);
        }
        let row = Rc::new(Row::new(path));
        state.rows.insert(key, Rc::clone(&row));
        row
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Shown {
    Idle,
    Cued {
        position: Duration,
        duration: Duration,
    },
    Loading,
    Playing {
        position: Duration,
        duration: Option<Duration>,
    },
    Paused {
        position: Duration,
        duration: Option<Duration>,
    },
    Ended {
        duration: Duration,
    },
    Failed(String),
}

impl Shown {
    fn of(snapshot: &Snapshot, path: &Path) -> Self {
        if snapshot.track.as_deref() != Some(path) {
            return Self::Idle;
        }
        let duration = snapshot.duration.filter(|value| !value.is_zero());
        let position = duration.map_or(snapshot.position, |end| snapshot.position.min(end));
        match &snapshot.state {
            PlaybackState::Idle => Self::Idle,
            PlaybackState::Loading => Self::Loading,
            PlaybackState::Playing => Self::Playing { position, duration },
            PlaybackState::Paused => Self::Paused { position, duration },
            PlaybackState::Ended => Self::Ended {
                duration: duration.unwrap_or(position),
            },
            PlaybackState::Failed(message) => Self::Failed(message.clone()),
        }
    }

    fn cued(self, row: &Row, label: &Label) -> Self {
        match (self, label.duration) {
            (Self::Idle, Some(duration)) => Self::Cued {
                position: row.cue.get().min(duration),
                duration,
            },
            (shown, _) => shown,
        }
    }

    fn duration(&self) -> Option<Duration> {
        match self {
            Self::Playing { duration, .. } | Self::Paused { duration, .. } => *duration,
            Self::Cued { duration, .. } | Self::Ended { duration } => Some(*duration),
            Self::Idle | Self::Loading | Self::Failed(_) => None,
        }
    }

    fn position(&self) -> Duration {
        match self {
            Self::Playing { position, .. }
            | Self::Paused { position, .. }
            | Self::Cued { position, .. } => *position,
            Self::Ended { duration } => *duration,
            Self::Idle | Self::Loading | Self::Failed(_) => Duration::ZERO,
        }
    }

    fn time(&self, compact: bool) -> Option<String> {
        match self {
            Self::Loading => Some("Loading…".to_owned()),
            Self::Idle | Self::Failed(_) => None,
            Self::Ended { duration } => Some(clock(*duration)),
            Self::Cued { position, duration } if compact && position.is_zero() => {
                Some(clock(*duration))
            }
            Self::Cued { .. } | Self::Playing { .. } | Self::Paused { .. } => {
                let position = clock(self.position());
                Some(match self.duration().filter(|_| !compact) {
                    Some(duration) => format!("{position} / {}", clock(duration)),
                    None => position,
                })
            }
        }
    }

    fn progress(&self) -> f32 {
        match self.duration() {
            Some(duration) if !duration.is_zero() => {
                (self.position().as_secs_f32() / duration.as_secs_f32()).clamp(0.0, 1.0)
            }
            _ => 0.0,
        }
    }
}

fn clock(time: Duration) -> String {
    let seconds = time.as_secs();
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

fn time_label(theme: &ArtisanTheme, value: String) -> Element {
    let mut style = TextRole::Caption.style(theme);
    style.letter_spacing_em = Some(0.0);
    style.families = vec![FontFamily::Named(theme.typography.mono.family.to_owned())];
    ui::Text::new(value)
        .text_style(style)
        .hsla_color(theme.colors.text_muted.to_reference_paint())
        .wrap(false)
        .build()
        .style(Style::new().flex_shrink(0.0))
}

fn track_path(source: &MediaSource, fetcher: Option<&MediaFetcher>, id: &str) -> Option<PathBuf> {
    match source.parsed() {
        Parsed::Data(payload) => {
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            payload.hash(&mut hasher);
            Some(PathBuf::from(format!("data/{}.audio", hasher.finish())))
        }
        Parsed::File { path, .. } => {
            let fetcher = fetcher?;
            let owner = fetcher.asset_owner(id, false);
            Some(PathBuf::from(format!(
                "forge/{}/{owner}/{path}",
                fetcher.scope()
            )))
        }
        Parsed::Url(url) => {
            if fetcher?.waits_for_consent(source) {
                return None;
            }
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            url.hash(&mut hasher);
            Some(PathBuf::from(format!("remote/{}.audio", hasher.finish())))
        }
        Parsed::Invalid => None,
    }
}
type Seek = Rc<dyn Fn(Duration)>;
#[derive(Clone, Copy, Debug, PartialEq)]
enum SeekCommand {
    Back,
    Forward,
    Start,
    End,
    To(f64),
}
impl SeekCommand {
    fn of_key(key: Key) -> Option<Self> {
        match key {
            Key::Named(NamedKey::Left | NamedKey::Down) => Some(Self::Back),
            Key::Named(NamedKey::Right | NamedKey::Up) => Some(Self::Forward),
            Key::Named(NamedKey::Home) => Some(Self::Start),
            Key::Named(NamedKey::End) => Some(Self::End),
            Key::Char(_) | Key::Named(_) => None,
        }
    }
    fn of_request(request: AccessibilityRequest) -> Option<Self> {
        match request {
            AccessibilityRequest::SetValue(seconds) => Some(Self::To(seconds)),
            AccessibilityRequest::Increment => Some(Self::Forward),
            AccessibilityRequest::Decrement => Some(Self::Back),
            AccessibilityRequest::ShowContextMenu => None,
        }
    }
    fn target(self, position: Duration, duration: Duration) -> Duration {
        match self {
            Self::Back => position.saturating_sub(SEEK_STEP),
            Self::Forward => position.saturating_add(SEEK_STEP).min(duration),
            Self::Start => Duration::ZERO,
            Self::End => duration,
            Self::To(seconds) => {
                Duration::try_from_secs_f64(seconds.clamp(0.0, duration.as_secs_f64()))
                    .unwrap_or(Duration::ZERO)
            }
        }
    }
}

fn play_button(
    row_id: &str,
    theme: &ArtisanTheme,
    shown: &Shown,
    name: &str,
    toggle: impl Fn() + 'static,
) -> Element {
    let (icon, action) = if matches!(shown, Shown::Playing { .. } | Shown::Loading) {
        (AssetId::TABLER_PLAYER_PAUSE_FILLED, "Pause")
    } else {
        (AssetId::TABLER_PLAYER_PLAY_FILLED, "Play")
    };
    let size = IconButtonSize::Md;
    IconButton::new(
        format!("{row_id}-button"),
        *theme, icon, format!("{action} {name}"), size, Finish::Floating(Underlay::Card),
    )
    .nested(size.edge() / 2.0, 0.0)
    .on_activate(move |event| {
        if !matches!(event.source, Some(ActivationSource::Pointer { button, .. }) if button != PointerButton::Primary) {
            toggle();
        }
    })
    .build()
}

fn transcript_view(
    row_id: &str,
    theme: &ArtisanTheme,
    transcript: &str,
    row: Rc<Row>,
    invalidate: Rc<dyn Fn()>,
) -> Element {
    let open = row.transcript.get() == Disclosure::Open;
    let toggle = Button::text(
        format!("{row_id}-transcript"),
        *theme,
        ButtonTone::Quiet,
        if open {
            "Hide transcript"
        } else {
            "Show transcript"
        },
    )
    .size(ButtonSize::Sm)
    .on_activate(move |_| {
        row.transcript.set(match row.transcript.get() {
            Disclosure::Open => Disclosure::Closed,
            Disclosure::Closed => Disclosure::Open,
        });
        invalidate();
    })
    .build()
    .aria_expanded(open);
    let mut column = ui::Container::column().style(
        Style::new()
            .width(Length::Pct(100.0))
            .min_width(Length::Px(0.0))
            .align(aqua_ui::AlignItems::START)
            .gap(Space::S4.px()),
    );
    column = column.child(toggle);
    if open {
        column = column.child(crate::ui::rich::narrative::callout::text(
            theme,
            transcript,
            TextRole::Label,
            theme.colors.text,
        ));
    }
    column.build()
}

impl AudioBlock {
    pub(crate) fn view(
        &self,
        id: &str,
        theme: &ArtisanTheme,
        media: &MediaServices,
        state: &AudioState,
        invalidate: &Rc<dyn Fn()>,
    ) -> Element {
        let theme = ArtisanTheme {
            typography: theme.typography,
            interaction: theme.interaction,
            ..*ArtisanTheme::for_mode_and_contrast(ThemeMode::Dark, theme.colors.contrast)
        };
        state.retain_rows(id, self.tracks.len());
        let tracks = self.tracks.iter().enumerate().map(|(index, track)| {
            let key = format!("{id}-track-{index}");
            let path = track_path(&track.src, Some(&media.fetcher), &key);
            TrackView {
                id: key,
                name: track.shown_name(),
                row: state.row(id, index, path),
                wake: crate::ui::media::wake_on(&state.0.borrow().wake),
                track,
                theme: &theme,
                media,
                invalidate,
            }
            .card()
        });
        ui::Container::column()
            .style(full_width())
            .spaced(Space::S8)
            .children(tracks)
            .build()
    }
}

fn full_width() -> Style {
    Style::new()
        .width(Length::Pct(100.0))
        .min_width(Length::Px(0.0))
}

struct TrackView<'a> {
    id: String,
    name: String,
    row: Rc<Row>,
    wake: aqua::mailbox::Wake,
    track: &'a Track,
    theme: &'a ArtisanTheme,
    media: &'a MediaServices,
    invalidate: &'a Rc<dyn Fn()>,
}

impl TrackView<'_> {
    fn card(&self) -> Element {
        let theme = self.theme;
        let audio = match self.row.active.poll(|| {
            self.media
                .audio_assets
                .lease(Some(&self.media.fetcher), self.row.waiter)
        }) {
            Visibility::Hidden => None,
            Visibility::Leaving => {
                self.row.preview.borrow_mut().take();

                None
            }
            Visibility::Visible => self.media.audio_assets.request(
                Some(&self.media.fetcher),
                &self.track.src,
                &self.id,
                self.row.waiter,
                Arc::clone(&self.wake),
            ),
        };
        let (controls, art, playing) = match audio {
            Some(Ok(bytes)) => {
                let path = self
                    .row
                    .path
                    .as_deref()
                    .expect("invariant: loaded audio has a source identity");
                let label = self
                    .row
                    .preview
                    .borrow_mut()
                    .get_or_insert_with(|| {
                        Preview::start(Arc::clone(&bytes), Arc::clone(&self.wake))
                    })
                    .label(&self.media.image_assets, self.row.waiter);
                let shown = Shown::of(&self.media.player.snapshot(), path).cued(&self.row, &label);
                let playing = matches!(shown, Shown::Playing { .. });
                self.row.tick(
                    playing || matches!(shown, Shown::Loading),
                    Arc::clone(&self.wake),
                );
                (self.controls(path, bytes, &shown), label.artwork, playing)
            }
            Some(Err(error)) => {
                self.row.tick(false, Arc::clone(&self.wake));
                (self.load_error(&error), None, false)
            }
            None => {
                self.row.tick(false, Arc::clone(&self.wake));
                (
                    TextRole::Label
                        .text(theme, "Loading…")
                        .hsla_color(theme.colors.text_muted.to_reference_paint())
                        .build(),
                    None,
                    false,
                )
            }
        };
        let details = ui::Container::column()
            .style(
                Style::new()
                    .flex_grow(1.0)
                    .flex_shrink(1.0)
                    .min_width(Length::Px(0.0)),
            )
            .spaced(Space::S4)
            .child(
                TextRole::Title
                    .text(theme, self.name.clone())
                    .wrap(false)
                    .overflow(OverflowMode::EndEllipsis)
                    .build()
                    .style(full_width()),
            )
            .child(controls)
            .build();
        let spacing = if self.compact() {
            Space::S12
        } else {
            Space::S16
        };
        let player = ui::Container::row()
            .style(full_width().align(aqua_ui::AlignItems::CENTER))
            .spaced(spacing)
            .child(vinyl::record(theme, art, &self.row.rotation, playing))
            .child(details)
            .build();
        let transcript = self.track.transcript.as_deref().map(|transcript| {
            transcript_view(
                &self.id,
                theme,
                transcript,
                Rc::clone(&self.row),
                Rc::clone(self.invalidate),
            )
        });
        let body = ui::Container::column()
            .style(full_width())
            .spaced(Space::S8)
            .child(self.row.active.demand.observe(Arc::clone(&self.wake)))
            .child(player)
            .children(transcript)
            .build();
        rimmed(theme, theme.colors.text_muted, spacing, body).style(full_width())
    }

    fn compact(&self) -> bool {
        self.media.width < TextRole::Caption.line_px(self.theme).mul_add(8.0, 220.0)
    }

    fn load_error(&self, error: &AudioLoadError) -> Element {
        if matches!(error, AudioLoadError::Remote) {
            let scope = self.media.fetcher.clone();
            let redraw = Rc::clone(self.invalidate);
            return Button::text(
                format!("{}-allow", self.id),
                *self.theme,
                ButtonTone::Neutral,
                "Load remote audio",
            )
            .size(ButtonSize::Sm)
            .on_activate(move |_| {
                scope.allow_remote();
                redraw();
            })
            .build();
        }
        let problem = Problem::caused_by(format!("Couldn't load {}.", self.name), error);
        let retryable = matches!(error, AudioLoadError::Load(MediaLoadError::Fetch(_)));
        self.notice(&problem, retryable)
    }

    fn notice(&self, problem: &Problem, retryable: bool) -> Element {
        let mut notice = ProblemNotice::new(format!("{}-problem", self.id), *self.theme, problem);
        if retryable {
            let assets = self.media.audio_assets.clone();
            let fetcher = self.media.fetcher.clone();
            let source = self.track.src.clone();
            let part = self.id.clone();
            let invalidate = Rc::clone(self.invalidate);
            notice = notice.action(
                Button::text(
                    format!("{}-retry", self.id),
                    *self.theme,
                    ButtonTone::Neutral,
                    "Try again",
                )
                .size(ButtonSize::Sm)
                .on_activate(move |_| {
                    assets.forget(Some(&fetcher), &source, &part);
                    invalidate();
                })
                .build(),
            );
        }
        notice.build()
    }

    fn controls(&self, path: &Path, bytes: Arc<[u8]>, shown: &Shown) -> Element {
        let theme = self.theme;
        let player = self.media.player.clone();
        let target = path.to_owned();
        let row = Rc::clone(&self.row);
        let redraw = Rc::clone(self.invalidate);
        let button = play_button(&self.id, theme, shown, &self.name, move || {
            match Shown::of(&player.snapshot(), &target) {
                Shown::Playing { .. } | Shown::Loading => player.pause(),
                Shown::Paused { .. } | Shown::Ended { .. } => player.resume(),
                Shown::Idle | Shown::Cued { .. } | Shown::Failed(_) => {
                    player.play_bytes_at(&target, Arc::clone(&bytes), row.cue.take());
                }
            }
            redraw();
        });
        let mut controls = ui::Container::row()
            .style(full_width().align(aqua_ui::AlignItems::CENTER))
            .spaced(if self.compact() {
                Space::S8
            } else {
                Space::S12
            })
            .child(button);
        if let Shown::Failed(detail) = shown {
            let problem = Problem::detailed("Couldn't play audio.", detail.clone());
            return controls.child(self.notice(&problem, false)).build();
        }
        let player = self.media.player.clone();
        let target = path.to_owned();
        let row = Rc::clone(&self.row);
        let redraw = Rc::clone(self.invalidate);
        let seek = Rc::new(move |at| {
            if player.snapshot().track.as_deref() == Some(&target) {
                player.seek(at);
            } else {
                row.cue.set(at);
            }
            redraw();
        });
        controls = controls.child(progress_line(&self.id, theme, shown, &self.name, seek));
        if self.media.width >= 240.0
            && let Some(time) = shown.time(self.compact())
        {
            controls = controls.child(time_label(theme, time));
        }
        controls.build()
    }
}

fn progress_line(id: &str, theme: &ArtisanTheme, shown: &Shown, name: &str, seek: Seek) -> Element {
    let progress = shown.progress();
    let background = theme
        .colors
        .text
        .at(Opacity::ProgressTrack)
        .to_reference_paint();
    let fill = vertical(theme.colors.action_top, theme.colors.action_bottom);
    let thumb = vertical(theme.colors.white, theme.colors.text_muted);
    let outline = Outline::of(theme);
    let line = ui::Canvas::new()
        .style(Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
        .on_paint(move |bounds| {
            let track = Rect {
                x: bounds.x,
                y: bounds.center().y - 2.5,
                w: bounds.w,
                h: 5.0,
            };
            let width = bounds.w * progress;
            let grip = Rect {
                x: bounds.x + width - 5.0,
                y: bounds.center().y - 5.0,
                w: 10.0,
                h: 10.0,
            };
            let mut items = vec![DisplayItem::BackgroundPaint {
                bounds: track,
                corners: CornerRadii::uniform(2.5),
                background: BackgroundPaint::Solid(background),
            }];
            if width > 0.0 {
                items.push(DisplayItem::BackgroundPaint {
                    bounds: Rect { w: width, ..track },
                    corners: CornerRadii::uniform(2.5),
                    background: fill,
                });
            }
            items.push(DisplayItem::BackgroundPaint {
                bounds: grip,
                corners: CornerRadii::uniform(5.0),
                background: thumb,
            });
            items.extend(outline.item(grip, 5.0));
            items
        })
        .build()
        .exclude_from_hit_testing();
    let bar = ui::Container::new()
        .style(
            Style::new()
                .flex_grow(1.0)
                .min_width(Length::Px(0.0))
                .height(Length::Px(28.0)),
        )
        .child(line);
    match shown.duration() {
        Some(length) if !length.is_zero() => {
            seekable(bar, theme, name, shown.position(), length, seek)
        }
        _ => bar.build(),
    }
    .with_key(format!("{id}-line"))
}

fn seekable(
    bar: ui::Container,
    theme: &ArtisanTheme,
    name: &str,
    position: Duration,
    length: Duration,
    seek: Seek,
) -> Element {
    let key_seek = Rc::clone(&seek);
    let pointer_seek = Rc::clone(&seek);
    let pointer = ui::Container::new()
        .style(Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
        .control(Control::Slider(SliderControl {
            range: SliderRange::new(0.0, length.as_secs_f64(), 0.001),
            value: position.as_secs_f64(),
            on_change: Some(Rc::new(move |seconds| {
                pointer_seek(SeekCommand::To(seconds).target(position, length));
            })),
        }))
        .build()
        .focusable(false)
        .aria_hidden()
        .cursor(aqua_core::CursorIcon::Pointer);
    bar.child(pointer)
        .build()
        .role(Role::Slider)
        .aria_label(format!("Seek {name}"))
        .aria_range(NumericRangeSemantics {
            min: 0.0,
            max: length.as_secs_f64(),
            value: position.as_secs_f64(),
            step: SEEK_STEP.as_secs_f64(),
        })
        .aria_value(format!("{} of {}", clock(position), clock(length)))
        .focusable(true)
        .focus_visible_style(focus_ring(theme))
        .on_input(InputKind::KeyDown, EventPhase::Bubble, move |event| {
            let RoutedInput::Native(InputEvent::KeyDown(key)) = &event.input else {
                return InputResponse::default();
            };
            let Some(command) = SeekCommand::of_key(key.key) else {
                return InputResponse::default();
            };
            key_seek(command.target(position, length));

            InputResponse {
                stop_propagation: true,
                ..InputResponse::handled()
            }
        })
        .on_accessibility_request(move |request| {
            if let Some(command) = SeekCommand::of_request(request) {
                seek(command.target(position, length));
            }
        })
        .on_input(InputKind::PointerDown, EventPhase::Bubble, |event| {
            if matches!(
                &event.input,
                RoutedInput::Native(InputEvent::PointerDown(_, PointerButton::Primary))
            ) {
                return InputResponse {
                    stop_propagation: true,
                    focus: FocusRequest::Focus,
                    ..InputResponse::default()
                };
            }
            InputResponse::default()
        })
}

#[cfg(test)]
#[path = "../../../../../tests/ui/rich/media/audio.rs"]
mod tests;
