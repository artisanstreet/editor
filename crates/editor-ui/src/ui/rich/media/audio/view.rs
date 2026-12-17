use super::{AudioBlock, Track, vinyl};
use crate::ui::kit::{
    Button, ButtonSize, ButtonTone, Finish, IconButton, IconButtonSize, ProblemNotice, Space,
    Spaced, TextRole,
};
use crate::ui::markdown::presenter::MediaServices;
use crate::ui::media::demand::{ActivePreview, Visibility};
use crate::ui::media::{
    audio::{AudioLoadError, Label, Preview},
    source::{MediaFetcher, MediaLoadError, MediaSource, Parsed},
    speaker::{Speaker, SpeakerState},
    timeline::{self, Drag, Seek, Timeline},
    volume::Output,
};
use crate::ui::theme::ArtisanTheme;
use aqua_core::PointerButton;
use aqua_text::{FontFamily, overflow::OverflowMode};
use aqua_ui::element::{Element, ui};
use aqua_ui::style::{Length, Style};
use aqua_ui::tree::ActivationSource;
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

static NEXT_WAITER: AtomicU64 = AtomicU64::new(1);

struct Row {
    active: ActivePreview,
    waiter: u64,
    path: Option<PathBuf>,
    cue: Cell<Duration>,
    drag: Cell<Option<Drag>>,
    transcript: Cell<Disclosure>,
    timer: RefCell<Option<AbortOnDropHandle<()>>>,
    preview: RefCell<Option<Preview>>,
    rotation: Cell<vinyl::Rotation>,
    speaker: SpeakerState,
}

impl Row {
    fn new(path: Option<PathBuf>) -> Self {
        Self {
            active: ActivePreview::default(),
            waiter: NEXT_WAITER.fetch_add(1, Ordering::Relaxed),
            path,
            cue: Cell::new(Duration::ZERO),
            drag: Cell::new(None),
            transcript: Cell::new(Disclosure::Closed),
            timer: RefCell::new(None),
            preview: RefCell::new(None),
            rotation: Cell::default(),
            speaker: SpeakerState::default(),
        }
    }

    fn seek(&self, player: &editor_audio::Player, seek: Seek) {
        match seek {
            Seek::Preview(drag) => {
                if self.drag.replace(Some(drag)).is_none()
                    && drag.resume
                    && player.snapshot().track == self.path
                {
                    player.pause();
                }
            }
            Seek::Commit(at) => {
                let resume = self.drag.take().is_some_and(|drag| drag.resume);
                let current = player.snapshot();
                if current.track == self.path {
                    player.seek(at);
                    if resume && current.duration.is_none_or(|length| at < length) {
                        player.resume();
                    }
                } else {
                    self.cue.set(at);
                }
            }
            Seek::Cancel => {
                if self.drag.take().is_some_and(|drag| drag.resume)
                    && player.snapshot().track == self.path
                {
                    player.resume();
                }
            }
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
                    if let Err(error) =
                        editor_core::runtime::sleep(Duration::from_millis(200)).await
                    {
                        tracing::warn!(%error, "couldn't schedule playback refresh");
                        return;
                    }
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
enum Slot {
    Inline(Rc<Row>),
    Virtual(std::rc::Weak<Row>),
}

impl Slot {
    fn row(&self) -> Option<Rc<Row>> {
        match self {
            Self::Inline(row) => Some(Rc::clone(row)),
            Self::Virtual(row) => row.upgrade(),
        }
    }
}

struct State {
    rows: HashMap<(String, usize), Slot>,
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
            .retain(|(block, index), slot| (block != id || *index < count) && slot.row().is_some());
    }
    fn row(&self, id: &str, index: usize, path: Option<PathBuf>, windowed: bool) -> Rc<Row> {
        let mut state = self.0.borrow_mut();
        let key = (id.to_owned(), index);
        if let Some(slot) = state.rows.get(&key)
            && matches!(slot, Slot::Virtual(_)) == windowed
            && let Some(row) = slot.row()
            && row.path == path
        {
            return row;
        }
        let row = Rc::new(Row::new(path));
        let slot = if windowed {
            Slot::Virtual(Rc::downgrade(&row))
        } else {
            Slot::Inline(Rc::clone(&row))
        };
        state.rows.insert(key, slot);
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
            Self::Cued { position, duration } if compact && position.is_zero() => {
                Some(timeline::length(*duration))
            }
            Self::Cued { .. } | Self::Playing { .. } | Self::Paused { .. } | Self::Ended { .. } => {
                let duration = self.duration();
                let position = timeline::elapsed(self.position(), duration);
                let Some(total) = duration.map(timeline::length) else {
                    return Some(position);
                };
                let width = total.len();
                Some(if compact {
                    format!("{position:>width$}")
                } else {
                    format!("{position:>width$} / {total}")
                })
            }
        }
    }

    fn timeline(&self) -> Option<Timeline> {
        Some(Timeline {
            position: self.position(),
            duration: self.duration().filter(|length| !length.is_zero())?,
            playing: matches!(self, Self::Playing { .. }),
        })
    }

    fn preview(self, drag: Option<Drag>) -> Self {
        match (drag, self.duration()) {
            (Some(drag), Some(duration)) => Self::Paused {
                position: drag.position,
                duration: Some(duration),
            },
            _ => self,
        }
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
        *theme, icon, format!("{action} {name}"), size, Finish::Plain,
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
        let count = self.tracks.len();
        state.retain_rows(id, count);
        let windowed = count > 6;
        let tracks = Arc::clone(&self.tracks);
        let block = id.to_owned();
        let state = state.clone();
        let theme = *theme;
        let media = media.clone();
        let invalidate = Rc::clone(invalidate);
        let height = theme.typography.size(100.0);
        let render = move |index: usize| {
            let track = &tracks[index];
            let key = format!("{block}-track-{index}");
            let path = track_path(&track.src, Some(&media.fetcher), &key);
            TrackView {
                id: key,
                name: track.shown_name(),
                row: state.row(&block, index, path, windowed),
                wake: crate::ui::media::wake_on(&state.0.borrow().wake),
                track,
                theme: &theme,
                media: &media,
                invalidate: &invalidate,
            }
            .view()
        };
        if windowed {
            return aqua_ui::collection::List::new()
                .items(0..count)
                .key(|index| *index)
                .virtualize()
                .estimated_row_height(Length::Px(height))
                .style(full_width().height(Length::Px(height * 4.0)))
                .row(move |index| render(*index))
                .build()
                .with_key(format!("{id}-tracks"));
        }
        ui::Container::column()
            .style(full_width())
            .spaced(Space::S8)
            .children((0..count).map(render))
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
    fn recording(&self) -> Option<Result<Arc<[u8]>, AudioLoadError>> {
        match self.row.active.poll(|| {
            self.media
                .audio_assets
                .lease(Some(&self.media.fetcher), self.row.waiter)
        }) {
            Visibility::Hidden => None,
            Visibility::Leaving => {
                self.row.preview.borrow_mut().take();
                self.row.speaker.close();

                None
            }
            Visibility::Visible => self.media.audio_assets.request(
                Some(&self.media.fetcher),
                &self.track.src,
                &self.id,
                self.row.waiter,
                Arc::clone(&self.wake),
            ),
        }
    }

    fn view(&self) -> Element {
        let theme = self.theme;
        let (controls, art, playing) = match self.recording() {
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
                let shown = Shown::of(&self.media.player.snapshot(), path)
                    .cued(&self.row, &label)
                    .preview(self.row.drag.get());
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
        let row = Rc::clone(&self.row);
        let wake = Arc::clone(&self.wake);
        let probe = crate::ui::media_frame::preview_probe(move |visible| {
            row.active.demand.update(visible, &wake);
        });
        ui::Container::column()
            .style(full_width())
            .spaced(Space::S8)
            .child(probe)
            .child(player)
            .children(transcript)
            .build()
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
                    player.set_volume(Output::Audio.current().percent());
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
        let bar = match shown.timeline() {
            Some(timeline) => {
                let player = self.media.player.clone();
                let drag = Rc::clone(&self.row);
                let row = Rc::clone(&self.row);
                let redraw = Rc::clone(self.invalidate);
                timeline.view(
                    theme,
                    format!("{}-line", self.id),
                    &self.name,
                    move || drag.drag.get(),
                    move |seek| {
                        row.seek(&player, seek);
                        redraw();
                    },
                )
            }
            None => timeline::unavailable(theme),
        };
        controls = controls.child(bar);
        if self.media.width >= 288.0
            && let Some(time) = shown.time(self.compact())
        {
            controls = controls.child(time_label(theme, time));
        }
        let player = self.media.player.clone();
        controls
            .child(
                Speaker {
                    key: self.id.clone(),
                    name: self.name.clone(),
                    state: self.row.speaker.clone(),
                    output: Output::Audio,
                    invalidate: Rc::clone(self.invalidate),
                    adjust: Rc::new(move |level| player.set_volume(level)),
                }
                .view(theme, Speaker::RAIL),
            )
            .build()
    }
}

#[cfg(test)]
#[path = "../../../../../tests/ui/rich/media/audio.rs"]
mod tests;
